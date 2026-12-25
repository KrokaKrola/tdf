use std::{borrow::Cow, io::stdout, num::NonZeroUsize};

use crossterm::{
	event::{Event, KeyCode, KeyModifiers, MouseEventKind},
	execute,
	terminal::{
		BeginSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
		enable_raw_mode
	}
};
use kittage::display::DisplayLocation;
use ratatui::{
	Frame,
	layout::{Constraint, Flex, Layout, Position, Rect},
	prelude::{Line, Text},
	style::{Color, Style},
	symbols::border,
	text::Span,
	widgets::{Block, Borders, Clear, Padding, Paragraph, Wrap}
};
use ratatui_image::Image;

use crate::{
	converter::{ConvertedImage, MaybeTransferred},
	kitty::{KittyDisplay, KittyReadyToDisplay},
	outline::{Heading, MenuAction, OutlineMenu},
	renderer::{RenderError, fill_default},
	skip::Skip,
	state::SavedView,
	view::{Cell, Mode, PageSize, Place, Screen, Slice, Viewport, Zoom}
};

const SCROLL_ROWS: i64 = 3;
const PAN_COLS: i32 = 4;
const MAX_COUNT: usize = 99_999;

pub struct Tui {
	name: String,
	view: Viewport,
	place_to_restore: Option<Place>,
	/// Number typed before a command, like the 5 in `5j`
	count: Option<usize>,
	jumped_from: Vec<Place>,
	jumped_back_from: Vec<Place>,
	last_render: LastRender,
	bottom_msg: BottomMessage,
	// we use `prev_msg` to, for example, restore the 'search results' message on the bottom after
	// jumping to a specific page
	prev_msg: Option<BottomMessage>,
	rendered: Vec<RenderedInfo>,
	page_constraints: PageConstraints,
	showing_help_msg: bool,
	outline_menu: Option<OutlineMenu>,
	is_kitty: bool
}

#[derive(Default)]
struct LastRender {
	// Used as a way to track if we need to draw the images, to save ratatui from doing a lot of
	// diffing work
	rect: Rect,
	pages_shown: usize,
	unused_width: u16
}

#[derive(Default)]
pub enum BottomMessage {
	#[default]
	Help,
	SearchResults(String),
	Error(String),
	Input(InputCommand),
	Reloaded
}

pub enum InputCommand {
	GoToPage(usize),
	Search(String)
}

struct PageConstraints {
	max_wide: Option<NonZeroUsize>,
	r_to_l: bool
}

#[derive(Clone, Copy, Debug)]
enum Direction {
	Up,
	Down,
	Left,
	Right
}
impl Direction {
	/// Flips the directions for vertical and horizonal panning.
	fn flip_mouse_xy(self) -> Self {
		match self {
			Self::Up => Self::Left,
			Self::Left => Self::Up,
			Self::Down => Self::Right,
			Self::Right => Self::Down
		}
	}
}

// This seems like a kinda weird struct because it holds two optionals but any representation
// within it is valid; I think it's the best way to represent it
#[derive(Default)]
pub struct RenderedInfo {
	// The image, if it has been rendered by `Converter` to that struct
	img: Option<ConvertedImage>,
	// The number of results for the current search term that have been found on this page. None if
	// we haven't checked this page yet
	// Also this isn't the most efficient representation of this value, but it's accurate, so like
	// whatever I guess
	num_results: Option<usize>
}

#[derive(PartialEq)]
pub struct RenderLayout {
	pub page_area: Rect,
	pub top_and_bottom: Option<(Rect, Rect)>
}

impl Tui {
	#[must_use]
	pub fn new(
		name: String,
		max_wide: Option<NonZeroUsize>,
		r_to_l: bool,
		is_kitty: bool,
		screen: Screen,
		saved: Option<SavedView>
	) -> Self {
		let (mode, zoom) = match &saved {
			// Other protocols can't show just a part of an image
			_ if !is_kitty => (Mode::Paged, Zoom::FitPage),
			Some(saved) => (saved.mode, saved.zoom),
			None => (Mode::Continuous, Zoom::Width(1.0))
		};
		let mut view = Viewport::new(screen, mode, zoom);
		view.set_horizontal_lock(saved.is_some_and(|s| s.horizontal_lock));

		Self {
			name,
			view,
			place_to_restore: saved.map(|s| s.place),
			count: None,
			jumped_from: vec![],
			jumped_back_from: vec![],
			prev_msg: None,
			bottom_msg: BottomMessage::Help,
			last_render: LastRender::default(),
			rendered: vec![],
			page_constraints: PageConstraints { max_wide, r_to_l },
			showing_help_msg: false,
			outline_menu: None,
			is_kitty
		}
	}

	#[must_use]
	pub fn page(&self) -> usize {
		self.view.page()
	}

	#[must_use]
	pub fn zoom(&self) -> Zoom {
		self.view.zoom()
	}

	#[must_use]
	pub fn screen(&self) -> Screen {
		self.view.screen()
	}

	pub fn set_screen(&mut self, screen: Screen) {
		self.view.set_screen(screen);
		self.force_redraw();
	}

	/// `None` until the document is loaded, so that we don't overwrite the last place with nothing
	#[must_use]
	pub fn view_to_save(&self) -> Option<SavedView> {
		(!self.rendered.is_empty()).then(|| SavedView {
			place: self.view.place(),
			mode: self.view.mode(),
			zoom: self.view.zoom(),
			horizontal_lock: self.view.horizontal_lock()
		})
	}

	fn force_redraw(&mut self) {
		self.last_render.rect = Rect::default();
	}

	/// Whether we're showing as many whole pages as fit side-by-side, with nothing to scroll
	fn shows_whole_pages(&self) -> bool {
		self.view.mode() == Mode::Paged && self.view.zoom() == Zoom::FitPage
	}

	#[must_use]
	pub fn main_layout(frame: &Frame<'_>, fullscreened: bool) -> RenderLayout {
		if fullscreened {
			RenderLayout {
				page_area: frame.area(),
				top_and_bottom: None
			}
		} else {
			let layout = Layout::default()
				.constraints([
					Constraint::Length(3),
					Constraint::Fill(1),
					Constraint::Length(3)
				])
				.horizontal_margin(2)
				.vertical_margin(1)
				.split(frame.area());

			RenderLayout {
				page_area: layout[1],
				top_and_bottom: Some((layout[0], layout[2]))
			}
		}
	}

	fn render_scrollable<'s>(&'s mut self, frame: &mut Frame<'_>, area: Rect) -> KittyDisplay<'s> {
		execute!(stdout(), BeginSynchronizedUpdate).unwrap();

		let slices = self.view.visible();
		self.last_render = LastRender {
			rect: frame.area(),
			pages_shown: slices.len(),
			unused_width: 0
		};

		let Some(first) = slices.first() else {
			Self::render_loading_in(frame, area);
			return KittyDisplay::ClearImages;
		};

		let mut to_display = Vec::with_capacity(slices.len());
		for (info, slice) in self.rendered[first.page..].iter_mut().zip(&slices) {
			let pos = Position {
				x: area.x + slice.screen_x,
				y: area.y + slice.screen_y
			};

			let Some(ConvertedImage::Kitty {
				img, px_w, px_h, ..
			}) = &mut info.img
			else {
				Self::render_loading_in(frame, Rect {
					x: pos.x,
					y: pos.y + slice.rows / 2,
					width: slice.cols,
					height: 1
				});
				continue;
			};

			if let Some(display_loc) = crop_image(
				slice,
				(*px_w, *px_h),
				self.view.page_px(slice.page),
				self.view.screen().cell
			) {
				to_display.push(KittyReadyToDisplay {
					img,
					page_num: slice.page,
					pos,
					display_loc
				});
			}
		}

		KittyDisplay::DisplayImages(to_display)
	}

	#[must_use]
	pub fn render<'s>(
		&'s mut self,
		frame: &mut Frame<'_>,
		full_layout: &RenderLayout
	) -> KittyDisplay<'s> {
		if self.showing_help_msg {
			self.render_help_msg(frame);
			return KittyDisplay::ClearImages;
		}

		if let Some(menu) = &self.outline_menu {
			menu.render(frame);
			return KittyDisplay::ClearImages;
		}

		if let Some(t_and_b) = full_layout.top_and_bottom {
			Self::render_top_and_bottom(
				t_and_b,
				self.view.page(),
				&self.rendered,
				&self.name,
				frame,
				&self.bottom_msg,
				&self.status()
			);
		}

		let mut img_area = full_layout.page_area;

		let size = frame.area();
		if size == self.last_render.rect {
			// If we haven't resized (and haven't used the Rect as a way to mark that we need to
			// resize this time), then go through every element in the buffer where any Image would
			// be written and set to skip it so that ratatui doesn't spend a lot of time diffing it
			// each re-render
			frame.render_widget(Skip, img_area);
			return KittyDisplay::NoChange;
		}

		if !self.shows_whole_pages() {
			return self.render_scrollable(frame, img_area);
		}

		let first_page = self.view.page();

		// here we calculate how many pages can fit in the available area.
		let mut test_area_w = img_area.width;
		// go through our pages, starting at the first one we want to view
		let mut page_sizes = self.rendered[first_page..]
			.iter_mut()
			// and get this to represent a count of how many we're looking at so far to render
			.enumerate()
			// and only take as many as are ready to be rendered
			.take_while(|(idx, page)| {
				let mut take = page.img.is_some();
				if let Some(max) = self.page_constraints.max_wide {
					take &= *idx < max.get();
				}
				take
			})
			// and map it to their width (in cells on the terminal, not pixels)
			.filter_map(|(_, page)| {
				page.img.as_mut().map(|img| {
					let (w, h) = img.w_h();
					(w, h, img)
				})
			})
			// and then take them as long as they won't overflow the available area.
			.take_while(|(width, _, _)| match test_area_w.checked_sub(*width) {
				Some(new_val) => {
					test_area_w = new_val;
					true
				}
				None => false
			})
			.collect::<Vec<_>>();

		if self.page_constraints.r_to_l {
			page_sizes.reverse();
		}

		if page_sizes.is_empty() {
			// If none are ready to render, just show the loading thing
			Self::render_loading_in(frame, img_area);
			KittyDisplay::ClearImages
		} else {
			execute!(stdout(), BeginSynchronizedUpdate).unwrap();

			let total_width = page_sizes.iter().map(|(w, _, _)| w).sum::<u16>();

			self.last_render.pages_shown = page_sizes.len();

			let unused_width = img_area.width - total_width;
			self.last_render.unused_width = unused_width;
			img_area.x += unused_width / 2;

			if let Some(total_height) = page_sizes.iter().map(|(_, h, _)| h).max() {
				// This subtraction might sporadicly fail while shrinking the window.
				if let Some(unused_height) = img_area.height.checked_sub(*total_height) {
					img_area.y += unused_height / 2;
				}
			}

			let to_display = page_sizes
				.into_iter()
				.enumerate()
				.filter_map(|(idx, (width, _, img))| {
					let maybe_img =
						Self::render_single_page(frame, img, Rect { width, ..img_area });
					img_area.x += width;
					maybe_img.map(|(img, pos)| KittyReadyToDisplay {
						img,
						page_num: idx + first_page,
						pos,
						display_loc: DisplayLocation::default()
					})
				})
				.collect::<Vec<_>>();

			// we want to set this at the very end so it doesn't get set somewhere halfway through and
			// then the whole diffing thing messes it up
			self.last_render.rect = size;

			KittyDisplay::DisplayImages(to_display)
		}
	}

	fn render_single_page<'img>(
		frame: &mut Frame<'_>,
		page_img: &'img mut ConvertedImage,
		img_area: Rect
	) -> Option<(&'img mut MaybeTransferred, Position)> {
		match page_img {
			ConvertedImage::Generic(page_img) => {
				frame.render_widget(Image::new(page_img), img_area);
				None
			}
			ConvertedImage::Kitty {
				img, ..
			} => Some((img, Position {
				x: img_area.x,
				y: img_area.y
			}))
		}
	}

	fn render_loading_in(frame: &mut Frame<'_>, area: Rect) {
		const LOADING_STR: &str = "Loading...";
		let inner_space =
			Layout::horizontal([Constraint::Length(const { LOADING_STR.len() as u16 })])
				.flex(Flex::Center)
				.split(area);

		let loading_span = Span::styled(LOADING_STR, Style::new().fg(Color::Cyan));

		frame.render_widget(loading_span, inner_space[0]);
	}

	fn change_page(
		&mut self,
		mut change: PageChange,
		amt: ChangeAmount,
		times: usize
	) -> Option<InputAction> {
		let diff = times
			* match amt {
				ChangeAmount::Single => 1,
				ChangeAmount::WholeScreen => self.last_render.pages_shown.max(1)
			};

		// This is a kinda weird way to switch around the controls for this sort of thing but it
		// allows it to be pretty centralized and avoids annoyingly duplicated match arms (since
		// we'd have to do `match key { 'h' if r_to_l | 'l' => {}}` and that doesn't play well with
		// `if` guards on match arms)
		if self.page_constraints.r_to_l {
			change = match change {
				PageChange::Next => PageChange::Prev,
				PageChange::Prev => PageChange::Next
			};
		}

		self.go_to_neighbor_page(change, diff)
	}

	fn go_to_neighbor_page(&mut self, change: PageChange, diff: usize) -> Option<InputAction> {
		let page = self.view.page();
		self.move_view(|view| {
			view.go_to_page(match change {
				PageChange::Next => page.saturating_add(diff),
				PageChange::Prev => page.saturating_sub(diff)
			});
		})
	}

	fn move_view(&mut self, f: impl FnOnce(&mut Viewport)) -> Option<InputAction> {
		let before = self.view.offset();
		f(&mut self.view);
		let after = self.view.offset();

		if before == after {
			return None;
		}
		self.force_redraw();
		Some(if before.0 == after.0 {
			InputAction::Redraw
		} else {
			InputAction::JumpingToPage(after.0)
		})
	}

	/// Same as [`Self::move_view`], but can be undone with ctrl+o
	fn jump(&mut self, f: impl FnOnce(&mut Viewport)) -> Option<InputAction> {
		let from = self.view.place();
		let action = self.move_view(f)?;
		self.jumped_from.push(from);
		self.jumped_back_from.clear();
		Some(action)
	}

	fn jump_back(&mut self) -> Option<InputAction> {
		let to = self.jumped_from.pop()?;
		self.jumped_back_from.push(self.view.place());
		self.move_view(|view| view.go_to_place(to))
	}

	fn jump_forward(&mut self) -> Option<InputAction> {
		let to = self.jumped_back_from.pop()?;
		self.jumped_from.push(self.view.place());
		self.move_view(|view| view.go_to_place(to))
	}

	/// For everything which changes the size of pages, or how they're laid out
	// Always returns an option because that's what `Self::handle_event` needs
	#[expect(clippy::unnecessary_wraps)]
	fn change_layout(&mut self, f: impl FnOnce(&mut Viewport)) -> Option<InputAction> {
		if !self.is_kitty {
			self.set_msg(MessageSetting::Some(BottomMessage::Error(
				"Zooming and scrolling need a terminal which supports the kitty image protocol"
					.into()
			)));
			return Some(InputAction::Redraw);
		}
		f(&mut self.view);
		self.force_redraw();
		Some(InputAction::LayoutChanged)
	}

	fn scroll(&mut self, rows: i64) -> Option<InputAction> {
		self.move_view(|view| view.scroll(rows))
	}

	fn flip_pages(&mut self, change: PageChange, times: usize) -> Option<InputAction> {
		if self.shows_whole_pages() {
			return self.change_page(change, ChangeAmount::WholeScreen, times);
		}
		self.go_to_neighbor_page(change, times)
	}

	fn horizontal_key(&mut self, change: PageChange, times: usize) -> Option<InputAction> {
		if self.view.can_pan() {
			let cols = change.sign() as i32 * PAN_COLS * times as i32;
			return self.move_view(|view| view.pan(cols));
		}
		self.change_page(change, ChangeAmount::Single, times)
	}

	fn screen_key(
		&mut self,
		change: PageChange,
		screen_part: ScreenPart,
		times: usize
	) -> Option<InputAction> {
		if self.shows_whole_pages() {
			return self.change_page(change, ChangeAmount::WholeScreen, times);
		}
		let screen_rows = i64::from(self.view.screen().rows);
		let rows = match screen_part {
			ScreenPart::Half => screen_rows / 2,
			// Same as vim, leave a bit of context
			ScreenPart::Full => screen_rows - 2
		}
		.max(1);
		self.scroll(change.sign() * rows * times as i64)
	}

	fn go_to_start(&mut self) -> Option<InputAction> {
		if self.shows_whole_pages() {
			return self.jump(|view| view.go_to_page(0));
		}
		self.jump(Viewport::go_to_start)
	}

	fn go_to_end(&mut self) -> Option<InputAction> {
		if self.shows_whole_pages() {
			return self.jump(|view| view.go_to_page(usize::MAX));
		}
		self.jump(Viewport::go_to_end)
	}

	fn has_search_results(&self, page: usize) -> bool {
		self.rendered[page].num_results.is_some_and(|num| num > 0)
	}

	// TODO: If we can't find one, then maybe like block until we've verified
	// all the pages have been checked?
	fn next_search_result(&mut self) -> Option<InputAction> {
		let page = (self.page() + 1..self.rendered.len()).find(|p| self.has_search_results(*p))?;
		self.jump(|view| view.go_to_page(page))
	}

	fn prev_search_result(&mut self) -> Option<InputAction> {
		let before = 0..self.page().min(self.rendered.len());
		let page = before.rev().find(|p| self.has_search_results(*p))?;
		self.jump(|view| view.go_to_page(page))
	}

	fn status(&self) -> String {
		let mut parts = Vec::new();
		if let Some(count) = self.count {
			parts.push(count.to_string());
		}
		if self.shows_whole_pages() {
			let num_rendered = self.rendered.iter().filter(|i| i.img.is_some()).count();
			parts.push(format!(
				"Rendered: {}%",
				num_rendered * 100 / self.rendered.len().max(1)
			));
		} else {
			parts.push(
				match self.view.mode() {
					Mode::Paged => "Paged",
					Mode::Continuous => "Scroll"
				}
				.into()
			);
			parts.push(match self.view.zoom() {
				Zoom::FitPage => "fit page".into(),
				Zoom::Width(factor) => format!("{:.0}%", factor * 100.0)
			});
		}
		if self.view.horizontal_lock() {
			parts.push("x-lock".into());
		}
		parts.join(" | ")
	}

	pub fn set_pages(&mut self, pages: Vec<PageSize>) {
		fill_default(&mut self.rendered, pages.len());
		self.view.set_pages(pages);
		if let Some(place) = self.place_to_restore.take() {
			self.view.go_to_place(place);
		}
		self.force_redraw();
	}

	pub fn page_ready(&mut self, img: ConvertedImage, page_num: usize, num_results: usize) {
		let page = self.view.page();
		// If this new image woulda fit within the available space on the last render AND it's
		// within the range where it might've been rendered with the last shown pages, then reset
		// the last rect marker so that all images are forced to redraw on next render and this one
		// is drawn with them
		if page_num >= page && page_num <= page + self.last_render.pages_shown {
			self.last_render.rect = Rect::default();
		} else {
			let img_w = img.w_h().0;
			if img_w <= self.last_render.unused_width {
				let num_fit = self.last_render.unused_width / img_w;
				if page_num >= page && (page + num_fit as usize) >= page_num {
					self.last_render.rect = Rect::default();
				}
			}
		}

		// We always just set this here because we handle reloading in the `set_n_pages` function.
		// If the document was reloaded, then It'll have the `set_n_pages` called to set the new
		// number of pages, so the vec will already be cleared
		self.rendered[page_num] = RenderedInfo {
			img: Some(img),
			num_results: Some(num_results)
		};
	}

	pub fn page_failed_display(&mut self, page_num: usize) {
		self.rendered[page_num].img = None;
	}

	pub fn got_num_results_on_page(&mut self, page_num: usize, num_results: usize) {
		self.rendered[page_num].num_results = Some(num_results);
	}

	pub fn render_top_and_bottom(
		(top_area, bottom_area): (Rect, Rect),
		page_num: usize,
		rendered: &[RenderedInfo],
		doc_name: &str,
		frame: &mut Frame<'_>,
		bottom_msg: &BottomMessage,
		status: &str
	) {
		// use the extra space here to add some padding to the right side
		let page_nums_text = format!("{} / {} ", page_num + 1, rendered.len());

		let top_block = Block::new()
			// use this first title to add a bit of padding to the left side
			.title_top(" ")
			.title_top(Span::styled(doc_name, Style::new().fg(Color::Cyan)))
			.title_top(
				Span::styled(&page_nums_text, Style::new().fg(Color::Cyan))
					.into_right_aligned_line()
			)
			.padding(Padding {
				bottom: 1,
				..Padding::default()
			})
			.borders(Borders::BOTTOM);

		frame.render_widget(top_block, top_area);

		let bottom_block = Block::new()
			.padding(Padding {
				top: 1,
				right: 2,
				left: 2,
				bottom: 0
			})
			.borders(Borders::TOP);
		let bottom_inside_block = bottom_block.inner(bottom_area);

		frame.render_widget(bottom_block, bottom_area);

		let bottom_layout = Layout::horizontal([
			Constraint::Fill(1),
			Constraint::Length(status.len() as u16)
		])
		.split(bottom_inside_block);

		let status_span = Span::styled(status, Style::new().fg(Color::Cyan));
		frame.render_widget(status_span, bottom_layout[1]);

		let (msg_str, color): (Cow<'_, str>, _) = match bottom_msg {
			BottomMessage::Help => ("?: Show help page".into(), Color::Blue),
			BottomMessage::Error(e) => (e.as_str().into(), Color::Red),
			BottomMessage::Input(input_state) => (
				match input_state {
					InputCommand::GoToPage(page) => format!("Go to: {page}"),
					InputCommand::Search(s) => format!("Search: {s}")
				}
				.into(),
				Color::Blue
			),
			BottomMessage::SearchResults(term) => {
				let num_found = rendered.iter().filter_map(|r| r.num_results).sum::<usize>();
				let num_searched =
					rendered.iter().filter(|r| r.num_results.is_some()).count() * 100;
				(
					format!(
						"Results for '{term}': {num_found} (searched: {}%)",
						num_searched / rendered.len().max(1)
					)
					.into(),
					Color::Blue
				)
			}
			BottomMessage::Reloaded => ("Document was reloaded!".into(), Color::Blue)
		};

		let span = Span::styled(msg_str, Style::new().fg(color));
		frame.render_widget(span, bottom_layout[0]);
	}

	pub fn show_outline(&mut self, headings: Vec<Heading>) {
		if headings.is_empty() {
			self.set_msg(MessageSetting::Some(BottomMessage::Error(
				"This document has no table of contents".into()
			)));
			return;
		}
		let current = headings
			.iter()
			.rposition(|h| self.view.has_reached_heading(h.page, h.y))
			.unwrap_or(0);
		self.outline_menu = Some(OutlineMenu::new(headings, current));
	}

	fn handle_menu_event(menu: &mut OutlineMenu, ev: &Event) -> MenuAction {
		match ev {
			Event::Key(key) => return menu.handle_key(*key),
			Event::Mouse(mouse) => match mouse.kind {
				MouseEventKind::ScrollDown => menu.select_next(1),
				MouseEventKind::ScrollUp => menu.select_prev(1),
				_ => ()
			},
			_ => ()
		}
		MenuAction::Stay
	}

	pub fn handle_event(&mut self, ev: &Event) -> Option<InputAction> {
		if let Some(menu) = &mut self.outline_menu {
			let action = Self::handle_menu_event(menu, ev);
			if matches!(action, MenuAction::Stay) {
				return Some(InputAction::Redraw);
			}
			self.outline_menu = None;
			self.force_redraw();
			return match action {
				MenuAction::GoTo { page, y } => self.jump(|view| view.go_to_heading(page, y)),
				MenuAction::Stay | MenuAction::Close => None
			}
			.or(Some(InputAction::Redraw));
		}

		match ev {
			Event::Key(key) => {
				match key.code {
					KeyCode::Char(c)
						if let BottomMessage::Input(InputCommand::Search(ref mut term)) =
							self.bottom_msg =>
					{
						term.push(c);
						InputAction::Redraw.into()
					}
					KeyCode::Char(c)
						if let BottomMessage::Input(InputCommand::GoToPage(_)) =
							self.bottom_msg && c == 'g' =>
					{
						self.set_msg(MessageSetting::Pop);
						self.go_to_start().or(Some(InputAction::Redraw))
					}
					KeyCode::Char(c)
						if let BottomMessage::Input(InputCommand::GoToPage(ref mut page)) =
							self.bottom_msg =>
						c.to_digit(10).map(|input_num| {
							*page = (*page * 10 + input_num as usize).min(MAX_COUNT);
							InputAction::Redraw
						}),
					KeyCode::Char(c) =>
						self.handle_command(c, key.modifiers.contains(KeyModifiers::CONTROL)),
					KeyCode::Backspace
						if let BottomMessage::Input(InputCommand::Search(ref mut term)) =
							self.bottom_msg =>
					{
						term.pop();
						InputAction::Redraw.into()
					}
					KeyCode::Right => self.handle_command('l', false),
					KeyCode::Left => self.handle_command('h', false),
					KeyCode::Down => self.handle_command('j', false),
					KeyCode::Up => self.handle_command('k', false),
					KeyCode::PageDown => self.handle_command('f', true),
					KeyCode::PageUp => self.handle_command('b', true),
					// It's what terminals send for ctrl+i
					KeyCode::Tab => self.jump_forward(),
					KeyCode::Esc if self.count.take().is_some() => Some(InputAction::Redraw),
					KeyCode::Esc => match (self.showing_help_msg, &self.bottom_msg) {
						(false, BottomMessage::Help) => Some(InputAction::QuitApp),
						_ => {
							// When we hit escape, we just want to pop off the current message and
							// show the underlying one.
							self.set_msg(MessageSetting::Pop);
							Some(InputAction::Redraw)
						}
					},
					KeyCode::Enter => {
						let mut default = BottomMessage::default();
						std::mem::swap(&mut self.bottom_msg, &mut default);
						let BottomMessage::Input(ref cmd) = default else {
							std::mem::swap(&mut self.bottom_msg, &mut default);
							return None;
						};

						match cmd {
							// Only forward the command if it's within range
							InputCommand::GoToPage(page) => {
								// We need to subtract 1 b/c they're tracked internally as
								// 0-indexed but input and displayed as 1-indexed
								let zero_page = page.saturating_sub(1);
								let rendered_len = self.rendered.len();

								if zero_page < rendered_len {
									self.jump(|view| view.go_to_page(zero_page))
										.or(Some(InputAction::Redraw))
								} else {
									self.set_msg(MessageSetting::Some(BottomMessage::Error(
										format!(
											"Cannot jump to page {page}; there are only {rendered_len} pages in the document"
										)
									)));
									Some(InputAction::Redraw)
								}
							}
							InputCommand::Search(term) => {
								let term = term.clone();

								// We only want to show search results if there would actually be
								// data to show
								if !term.is_empty() {
									self.set_msg(MessageSetting::Some(
										BottomMessage::SearchResults(term.clone())
									));
								} else {
									// else, if it's not empty, we just want to reset the bottom
									// area to show the default data; we don't want it to like show
									// the data from a previous search
									self.set_msg(MessageSetting::Reset);
								}

								// Reset all the search results
								for img in &mut self.rendered {
									img.num_results = None;
								}
								// but we still want to tell the rest of the system that we set the
								// search term to '' so that they can re-render the pages wthout
								// the highlighting
								Some(InputAction::Search(term))
							}
						}
					}
					_ => None
				}
			}
			Event::Mouse(mouse) => {
				let mut handle_scroll = |mut direction: Direction| {
					if self.shows_whole_pages() {
						let (change, amount) = match direction {
							Direction::Right => (PageChange::Next, ChangeAmount::Single),
							Direction::Down => (PageChange::Next, ChangeAmount::WholeScreen),
							Direction::Left => (PageChange::Prev, ChangeAmount::Single),
							Direction::Up => (PageChange::Prev, ChangeAmount::WholeScreen)
						};
						return self.change_page(change, amount, 1);
					}

					if mouse.modifiers.contains(KeyModifiers::CONTROL) {
						return match direction {
							Direction::Up => self.change_layout(|view| view.zoom_by_steps(1)),
							Direction::Down => self.change_layout(|view| view.zoom_by_steps(-1)),
							Direction::Left | Direction::Right => None
						};
					}
					if mouse.modifiers.contains(KeyModifiers::SHIFT) {
						direction = direction.flip_mouse_xy();
					}
					self.move_view(|view| match direction {
						Direction::Up => view.scroll_with_wheel(-1),
						Direction::Down => view.scroll_with_wheel(1),
						Direction::Left => view.pan(-2),
						Direction::Right => view.pan(2)
					})
				};
				match mouse.kind {
					MouseEventKind::ScrollRight => handle_scroll(Direction::Right),
					MouseEventKind::ScrollDown => handle_scroll(Direction::Down),
					MouseEventKind::ScrollLeft => handle_scroll(Direction::Left),
					MouseEventKind::ScrollUp => handle_scroll(Direction::Up),
					_ => None
				}
			}
			Event::Resize(_, _) => Some(InputAction::Redraw),
			_ => None
		}
	}

	fn handle_command(&mut self, c: char, ctrl: bool) -> Option<InputAction> {
		if !ctrl
			&& let Some(digit) = c.to_digit(10)
			&& (digit > 0 || self.count.is_some())
		{
			let count = self.count.unwrap_or(0) * 10 + digit as usize;
			self.count = Some(count.min(MAX_COUNT));
			return Some(InputAction::Redraw);
		}

		let count = self.count.take();
		let action = if ctrl {
			self.handle_ctrl_command(c, count.unwrap_or(1))
		} else {
			self.handle_plain_command(c, count)
		};
		// Even if the command did nothing, we have to stop showing the count
		action.or_else(|| count.map(|_| InputAction::Redraw))
	}

	fn handle_ctrl_command(&mut self, c: char, times: usize) -> Option<InputAction> {
		match c {
			'd' => self.screen_key(PageChange::Next, ScreenPart::Half, times),
			'u' => self.screen_key(PageChange::Prev, ScreenPart::Half, times),
			'f' => self.screen_key(PageChange::Next, ScreenPart::Full, times),
			'b' => self.screen_key(PageChange::Prev, ScreenPart::Full, times),
			'e' => self.scroll(times as i64),
			'y' => self.scroll(-(times as i64)),
			'o' => self.jump_back(),
			'i' => self.jump_forward(),
			'z' => Some(self.suspend()),
			_ => None
		}
	}

	fn handle_plain_command(&mut self, c: char, count: Option<usize>) -> Option<InputAction> {
		let times = count.unwrap_or(1);
		match c {
			'j' => self.flip_pages(PageChange::Next, times),
			'k' => self.flip_pages(PageChange::Prev, times),
			'l' => self.horizontal_key(PageChange::Next, times),
			'h' => self.horizontal_key(PageChange::Prev, times),
			'J' => self.scroll(SCROLL_ROWS * times as i64),
			'K' => self.scroll(-SCROLL_ROWS * times as i64),
			' ' => self.screen_key(PageChange::Next, ScreenPart::Full, times),
			'L' | 'H' => {
				let quarter_screen = i32::from(self.view.screen().cols / 4).max(1);
				let sign = if c == 'L' { 1 } else { -1 };
				self.move_view(|view| view.pan(sign * quarter_screen * times as i32))
			}
			'0' => self.move_view(Viewport::pan_to_left_edge),
			'$' => self.move_view(Viewport::pan_to_right_edge),
			'g' | 'G' if let Some(page) = count =>
				self.jump(|view| view.go_to_page(page.saturating_sub(1))),
			'g' => {
				self.set_msg(MessageSetting::Some(BottomMessage::Input(
					InputCommand::GoToPage(0)
				)));
				Some(InputAction::Redraw)
			}
			'G' => self.go_to_end(),
			's' => self.change_layout(|view| {
				view.set_mode(match view.mode() {
					Mode::Paged => Mode::Continuous,
					Mode::Continuous => Mode::Paged
				});
			}),
			'x' => self.change_layout(|view| view.set_horizontal_lock(!view.horizontal_lock())),
			'z' => self.change_layout(Viewport::toggle_fit_page),
			'o' | '+' => self.change_layout(|view| view.zoom_by_steps(times as i32)),
			'O' | '-' => self.change_layout(|view| view.zoom_by_steps(-(times as i32))),
			'=' => self.change_layout(|view| view.set_zoom(Zoom::Width(1.0))),
			'r' => {
				self.view.rotate();
				for page in &mut self.rendered {
					page.img = None;
				}
				self.force_redraw();
				Some(InputAction::Rotate)
			}
			'/' => {
				self.set_msg(MessageSetting::Some(BottomMessage::Input(
					InputCommand::Search(String::new())
				)));
				Some(InputAction::Redraw)
			}
			'n' => self.next_search_result(),
			'N' => self.prev_search_result(),
			'i' => Some(InputAction::Invert),
			'f' => Some(InputAction::Fullscreen),
			'?' => {
				self.showing_help_msg = true;
				Some(InputAction::Redraw)
			}
			't' => Some(InputAction::LoadOutline),
			'q' => Some(InputAction::QuitApp),
			_ => None
		}
	}

	fn suspend(&mut self) -> InputAction {
		// [todo] better error handling here?

		let mut backend = stdout();
		execute!(
			&mut backend,
			LeaveAlternateScreen,
			crossterm::cursor::Show,
			crossterm::event::DisableMouseCapture
		)
		.unwrap();
		disable_raw_mode().unwrap();

		#[cfg(unix)]
		{
			// This process will hang after the SIGSTOP call until we get
			// foregrounded again by something else, at which point we need to
			// re-setup everything so that it all gets drawn again.
			nix::sys::signal::kill(
				nix::unistd::Pid::this(),
				nix::sys::signal::Signal::SIGSTOP
			)
			.unwrap();
		}

		enable_raw_mode().unwrap();
		execute!(
			&mut backend,
			EnterAlternateScreen,
			crossterm::cursor::Hide,
			crossterm::event::EnableMouseCapture
		)
		.unwrap();

		self.force_redraw();
		InputAction::Redraw
	}

	pub fn show_error(&mut self, err: RenderError) {
		self.set_msg(MessageSetting::Some(BottomMessage::Error(match err {
			RenderError::Notify(e) => format!("Auto-reload failed: {e}"),
			RenderError::Doc(e) => format!("Couldn't process document: {e}"),
			RenderError::Outline(e) => format!("Couldn't read the table of contents: {e}"),
			RenderError::Converting(e) => format!("Couldn't convert page after rendering: {e}")
		})));
	}

	// We have `msg` as optional so that if they reset it to none, it'll replace it with
	// `prev_msg`, but if they reset it to something else, it'll put the current thing in prev_msg
	pub fn set_msg(&mut self, msg: MessageSetting) {
		match msg {
			MessageSetting::Some(mut msg) => {
				std::mem::swap(&mut self.bottom_msg, &mut msg);
				self.prev_msg = Some(msg);
			}
			MessageSetting::Default => self.set_msg(MessageSetting::Some(BottomMessage::default())),
			MessageSetting::Reset => {
				self.prev_msg = None;
				self.bottom_msg = BottomMessage::default();
			}
			MessageSetting::Pop =>
				if self.showing_help_msg {
					self.last_render.rect = Rect::default();
					self.showing_help_msg = false;
				} else {
					self.bottom_msg = self.prev_msg.take().unwrap_or_default();
				},
		}
	}

	pub fn render_help_msg(&self, frame: &mut Frame<'_>) {
		let frame_area = frame.area();
		frame.render_widget(Clear, frame_area);

		let block = Block::new()
			.title("Help")
			.padding(Padding::proportional(1))
			.borders(Borders::ALL)
			.border_set(border::ROUNDED)
			.border_style(Color::Blue);

		let help_sections = [
			Text::from(HELP_PAGE),
			// just some spacing
			Text::from(""),
			if self.is_kitty {
				Text::from(KITTY_HELP)
			} else {
				Text::from("Not using kitty, kitty-specific keybindings hidden")
					.style(Color::DarkGray)
			}
		];

		let max_w: u16 = help_sections
			.iter()
			.flat_map(|section| section.lines.as_slice())
			// We don't really need full unicode-width since we're using all ascii for the help
			// pages, but this is the function they give us.
			.map(Line::width)
			.max()
			.unwrap_or_default()
			.try_into()
			.expect("Every help text line must be shorter than u16::MAX");

		let layout = Layout::horizontal([
			Constraint::Fill(1),
			Constraint::Length(max_w + 6),
			Constraint::Fill(1)
		])
		.split(frame_area);

		let block_area = Layout::vertical([
			Constraint::Fill(1),
			Constraint::Length(
				u16::try_from(help_sections.iter().map(|s| s.lines.len()).sum::<usize>()).unwrap()
					+ 4
			),
			Constraint::Fill(1)
		])
		.split(layout[1]);

		let mut block_inner = block.inner(block_area[1]);

		frame.render_widget(block, block_area[1]);

		for section in help_sections {
			let section_lines = section.lines.len();
			let span = Paragraph::new(section).wrap(Wrap { trim: false });
			frame.render_widget(span, block_inner);
			block_inner.y += u16::try_from(section_lines).unwrap();
		}
	}
}

/// Which part of the page's image to show for `slice`. `expected_px` is the size that the page
/// should have at the current zoom; the image might differ from it if it's yet to be re-rendered.
fn crop_image(
	slice: &Slice,
	(img_w, img_h): (u32, u32),
	(expected_w, expected_h): (f32, f32),
	cell: Cell
) -> Option<DisplayLocation> {
	const ROUNDING_ERROR_PX: f32 = 2.0;

	let is_exact = (img_w as f32 - expected_w).abs() <= ROUNDING_ERROR_PX
		&& (img_h as f32 - expected_h).abs() <= ROUNDING_ERROR_PX;
	let (x_scale, y_scale) = if is_exact {
		(1.0, 1.0)
	} else {
		(img_w as f32 / expected_w, img_h as f32 / expected_h)
	};

	let to_px = |cells: u32, cell_px: u16, scale: f32| {
		(cells as f32 * f32::from(cell_px) * scale).round() as u32
	};
	let x = to_px(slice.from_col, cell.width, x_scale);
	let y = to_px(slice.from_row, cell.height, y_scale);
	let width = to_px(slice.cols.into(), cell.width, x_scale).min(img_w.saturating_sub(x));
	let height = to_px(slice.rows.into(), cell.height, y_scale).min(img_h.saturating_sub(y));

	// Kitty takes a size of 0 to mean the whole image
	if width == 0 || height == 0 {
		return None;
	}

	// If we don't say how many cells to fill, it's shown pixel-for-pixel, without any blurring
	let (columns, rows) = if is_exact {
		(0, 0)
	} else {
		(slice.cols, slice.rows)
	};

	Some(DisplayLocation {
		x,
		y,
		width,
		height,
		columns,
		rows,
		..DisplayLocation::default()
	})
}

static HELP_PAGE: &str = "\
j, k, down, up         start of next/previous page
J, K, wheel, trackpad  scroll
h, l, left, right      pan if the page is too wide, otherwise flip pages
gg, G                  start/end (of the page if paged & zoomed in)
g42 enter, 42g, 42G    go to page 42
ctrl+o, ctrl+i         back/forward through jumps
t                      table of contents (j/k to move, / to filter, enter to go)
/, n, N                search, next/previous page with results
i, r, f                invert colors, rotate, fullscreen
?, q, ctrl+z           this page, quit, suspend
esc                    cancel, or quit if there's nothing to cancel
5j, 3J, ...            most commands can be repeated with a number \
";

static KITTY_HELP: &str = "\
s                      switch between continuous scrolling and pages
x                      lock horizontal position
z                      switch between whole page and zoomed in
o/O, +/-, ctrl+wheel   zoom in/out
=                      fit page to the width of the screen
ctrl+d, ctrl+u         scroll half a screen
ctrl+f, ctrl+b, space  scroll a whole screen
ctrl+e, ctrl+y         scroll a single line
H, L, 0, $             pan by a lot, pan to left/right edge \
";

pub enum InputAction {
	Redraw,
	JumpingToPage(usize),
	LayoutChanged,
	LoadOutline,
	Search(String),
	QuitApp,
	Invert,
	Rotate,
	Fullscreen
}

#[derive(Copy, Clone)]
enum PageChange {
	Prev,
	Next
}

impl PageChange {
	fn sign(self) -> i64 {
		match self {
			Self::Prev => -1,
			Self::Next => 1
		}
	}
}

#[derive(Copy, Clone)]
enum ChangeAmount {
	WholeScreen,
	Single
}

#[derive(Copy, Clone)]
enum ScreenPart {
	Half,
	Full
}

pub enum MessageSetting {
	Some(BottomMessage),
	Default,
	Reset,
	Pop
}
