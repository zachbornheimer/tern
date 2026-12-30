//! The screen as a document: plain text, HTML or ANSI text, for captures
//! (a session daemon's `Capture`, which scripts read instead of pixels).
//!
//! A capture covers the active screen's rows, under the scrollback when
//! asked (the alternate screen has none). Rows a program wrapped join into
//! their logical line, trailing blanks are trimmed and the empty lines below
//! the last written one are left out. A lens block's anchor row reads as the
//! block's output: its lines as a terminal shows them for text and HTML, its
//! raw bytes for ANSI.

use std::fmt::Write as _;

use stencil_color::Rgb8;

use super::{Screen, history::write_sgr};
use crate::{
	cell::{Attrs, Cell, Color, Line, Pen, Style, Underline},
	surface::SurfaceMode,
};

/// How [`Screen::capture`] writes the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptureFormat {
	/// The characters only.
	Text,
	/// A `<pre>` with a `<span>` per run of styled cells, its colors inline
	/// as the screen's palette resolves them.
	Html,
	/// The characters with SGR sequences for their colors and attributes.
	Ansi,
}

/// What a capture includes beyond the screen's visible cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capture {
	/// Include the active screen's scrollback.
	pub scrollback: bool,
	/// Include surface main-region text for text and HTML.
	pub surfaces:   bool,
}

impl Screen {
	/// The active screen as `format`, including the extras selected by `what`:
	/// one logical line per line of output, each ending in a newline.
	#[must_use]
	pub fn capture(&self, format: CaptureFormat, what: Capture) -> String {
		let base = self.resolve(&Pen::default(), false);
		let mut sink = Sink {
			screen: self,
			base: (base.fg, base.bg),
			format,
			out: String::new(),
			text: String::new(),
			cells: Vec::new(),
			lines: 0,
		};
		if format == CaptureFormat::Html {
			let _ = write!(
				sink.out,
				"<pre style=\"color:{};background-color:{}\">",
				hex(base.fg),
				hex(base.bg)
			);
		}
		if what.surfaces
			&& format != CaptureFormat::Ansi
			&& let Some(surface) = self.tsp.surfaces.page()
		{
			for line in surface.doc.text().lines() {
				sink.text_line(line);
			}
		} else {
			let mut lines = LogicalLines::new(&mut sink);
			self.capture_rows(&mut lines, self.capture_first(what.scrollback), what.surfaces);
			lines.close();
		}
		if format == CaptureFormat::Html {
			sink.out.push_str("\n</pre>\n");
		}
		sink.out
	}

	/// The first range row a capture covers.
	const fn capture_first(&self, scrollback: bool) -> i64 {
		if scrollback && !self.alt_screen() {
			-(self.scroll.history.len() as i64)
		} else {
			0
		}
	}

	/// Writes the rows from range row `first` down to `lines`, holding one
	/// page of the scrollback at a time. A lens block's anchor row stands for
	/// its output: the lines of its screen, replayed here, or for ANSI its raw
	/// bytes.
	fn capture_rows(&self, lines: &mut LogicalLines<'_, '_>, first: i64, surfaces: bool) {
		let raw = lines.sink.format == CaptureFormat::Ansi;
		let mut reader = self.row_reader();
		let mut skip = 0usize;
		for row in first..self.rows as i64 {
			let Some(line) = reader.at_range(row) else {
				continue;
			};
			if skip > 0 {
				if line.surface.is_none() {
					skip -= 1;
					continue;
				}
				skip = 0;
			}
			let surface = line.surface.and_then(|key| self.tsp.surfaces.get(key));
			if let Some(block) = surface.filter(|s| s.mode() == SurfaceMode::Block) {
				if raw {
					lines.insert().raw(block.block_raw().unwrap_or_default());
				} else if let Some(output) = block.block_raw() {
					lines.block(&Self::block_screen(output, block.block_cols()));
				} else {
					lines.close();
				}
				skip = block.covered_rows().saturating_sub(1);
				continue;
			}
			if surfaces
				&& !raw
				&& let Some(surface) = surface
			{
				let mut text = surface.doc.text();
				if text.ends_with('\n') {
					text.pop();
				}
				if text.is_empty() {
					lines.close();
				} else {
					lines.insert().text_line(&text);
				}
				continue;
			}
			lines.row(line);
		}
	}

	/// The inline CSS that draws `pen` over the default colors `fg` and
	/// `bg`; empty when it looks like them.
	fn html_style(&self, pen: &Pen, fg: Rgb8, bg: Rgb8) -> String {
		let colors = self.resolve(pen, false);
		let mut style = String::new();
		if colors.fg != fg {
			let _ = write!(style, "color:{};", hex(colors.fg));
		}
		if colors.bg != bg {
			let _ = write!(style, "background-color:{};", hex(colors.bg));
		}
		if pen.attrs.contains(Attrs::BOLD) {
			style.push_str("font-weight:bold;");
		}
		if pen.attrs.contains(Attrs::DIM) {
			style.push_str("opacity:0.5;");
		}
		if pen.attrs.contains(Attrs::ITALIC) {
			style.push_str("font-style:italic;");
		}
		let underline = match pen.underline {
			Underline::None => None,
			Underline::Straight => Some("underline"),
			Underline::Double => Some("underline double"),
			Underline::Curly => Some("underline wavy"),
			Underline::Dotted => Some("underline dotted"),
			Underline::Dashed => Some("underline dashed"),
		};
		let strike = pen.attrs.contains(Attrs::STRIKE);
		match (underline, strike) {
			(Some(line), true) => {
				let _ = write!(style, "text-decoration:{line} line-through;");
			},
			(Some(line), false) => {
				let _ = write!(style, "text-decoration:{line};");
			},
			(None, true) => style.push_str("text-decoration:line-through;"),
			(None, false) => {},
		}
		if underline.is_some() && pen.underline_color != Color::Default {
			let _ = write!(style, "text-decoration-color:{};", hex(colors.underline));
		}
		style
	}
}

/// A capture being written: each logical line goes into `out` as it ends, so
/// no row is held once read.
struct Sink<'s> {
	/// Whose palette colors HTML.
	screen: &'s Screen,
	/// The screen's default foreground and background.
	base:   (Rgb8, Rgb8),
	format: CaptureFormat,
	out:    String,
	/// The logical line being joined.
	text:   String,
	/// Each of its cells' style and end in `text`; not kept for plain text.
	cells:  Vec<(Style, usize)>,
	/// Lines written.
	lines:  usize,
}

impl Sink<'_> {
	fn start_line(&mut self) {
		if self.format == CaptureFormat::Html && self.lines > 0 {
			self.out.push('\n');
		}
		self.lines += 1;
	}

	fn end_line(&mut self) {
		if self.format != CaptureFormat::Html {
			self.out.push('\n');
		}
	}

	/// Joins the first `len` cells of `line` to the logical line.
	fn row(&mut self, line: &Line, len: usize) {
		for col in 0..len {
			line.push_text(col, &mut self.text);
			if self.format != CaptureFormat::Text {
				self
					.cells
					.push((line.cells()[col].style(), self.text.len()));
			}
		}
	}

	/// Writes the first `end` cells of the joined line; nothing at zero.
	fn finish_line(&mut self, end: usize) {
		if end > 0 {
			self.start_line();
			match self.format {
				// A styled space keeps the line even when trim_end removes its
				// text.
				CaptureFormat::Text => self.out.push_str(self.text.trim_end()),
				CaptureFormat::Html => self.html_cells(end),
				CaptureFormat::Ansi => self.ansi_cells(end),
			}
			self.end_line();
		}
		self.text.clear();
		self.cells.clear();
	}

	/// A `<span>` for each run of cells that differs from the default colors.
	fn html_cells(&mut self, end: usize) {
		let (fg, bg) = self.base;
		let mut from = 0;
		for run in self.cells[..end].chunk_by(|a, b| a.0 == b.0) {
			let to = run[run.len() - 1].1;
			let style = self.screen.html_style(&run[0].0.pen(), fg, bg);
			if style.is_empty() {
				escape_html(&self.text[from..to], &mut self.out);
			} else {
				let _ = write!(self.out, "<span style=\"{style}\">");
				escape_html(&self.text[from..to], &mut self.out);
				self.out.push_str("</span>");
			}
			from = to;
		}
	}

	/// An SGR sequence wherever the pen changes, reset at the end of a line
	/// that is not in the default pen.
	fn ansi_cells(&mut self, end: usize) {
		let mut style = Style::DEFAULT;
		let mut from = 0;
		for &(next, to) in &self.cells[..end] {
			if next != style {
				style = next;
				write_sgr(&style.pen(), &mut self.out);
			}
			self.out.push_str(&self.text[from..to]);
			from = to;
		}
		if style != Style::DEFAULT {
			self.out.push_str("\x1b[m");
		}
	}

	/// A line of a surface document's text.
	fn text_line(&mut self, text: &str) {
		self.start_line();
		if self.format == CaptureFormat::Html {
			escape_html(text, &mut self.out);
		} else {
			self.out.push_str(text.trim_end());
		}
		self.end_line();
	}

	/// A lens block's raw output as the command wrote it, for ANSI, reset
	/// after when it holds escape sequences.
	fn raw(&mut self, raw: &str) {
		self.lines += 1;
		self.out.push_str(raw);
		if raw.contains('\x1b') {
			self.out.push_str("\x1b[m");
		}
		if !raw.is_empty() && !self.out.ends_with('\n') {
			self.out.push('\n');
		}
	}
}

/// Joins wrapped rows and defers empty lines until something follows them.
struct LogicalLines<'a, 's> {
	sink:  &'a mut Sink<'s>,
	open:  bool,
	/// Cells accumulated so far, including padding between wrapped rows.
	width: usize,
	/// Cell count through the last cell that survives `plain_blank`.
	end:   usize,
	empty: usize,
}

impl<'a, 's> LogicalLines<'a, 's> {
	const fn new(sink: &'a mut Sink<'s>) -> Self {
		Self { sink, open: false, width: 0, end: 0, empty: 0 }
	}

	fn row(&mut self, line: &Line) {
		// A row anchoring a surface holds no text.
		if line.surface.is_none() {
			let mut end = line.content_len();
			while end > 0 && plain_blank(line, end - 1) {
				end -= 1;
			}
			if end > 0 {
				self.end = self.width + end;
			}
			let len = if line.wrapped {
				line.cells().len()
			} else {
				end
			};
			self.sink.row(line, len);
			self.width += len;
		}
		self.open = true;
		if !line.wrapped {
			self.close();
		}
	}

	fn close(&mut self) {
		if !self.open {
			return;
		}
		if self.end == 0 {
			self.empty += 1;
		} else {
			self.flush_empty();
		}
		self.sink.finish_line(self.end);
		self.open = false;
		self.width = 0;
		self.end = 0;
	}

	fn flush_empty(&mut self) {
		for _ in 0..std::mem::take(&mut self.empty) {
			self.sink.start_line();
			self.sink.end_line();
		}
	}

	/// Ends a wrap for a line written whole, after the deferred empty ones.
	fn insert(&mut self) -> &mut Sink<'s> {
		self.close();
		self.flush_empty();
		self.sink
	}

	/// The lines of `screen`, a block's replayed output, in its anchor row's
	/// place: they end a wrap, and the empty lines below its last are dropped.
	fn block(&mut self, screen: &Screen) {
		self.close();
		let before = self.sink.lines;
		let mut output = LogicalLines::new(&mut *self.sink);
		output.empty = self.empty;
		screen.capture_rows(&mut output, screen.capture_first(true), false);
		output.close();
		if self.sink.lines != before {
			self.empty = 0;
		}
	}
}

/// Whether cell `col` of `line` shows nothing: a blank or a space in the
/// default background, neither underlined nor inverse.
fn plain_blank(line: &Line, col: usize) -> bool {
	let cell: Cell = line.cells()[col];
	if !matches!(cell.ch(), '\0' | ' ') || cell.has_extra() || cell.multicell().is_some() {
		return false;
	}
	let pen = cell.pen();
	pen.bg == Color::Default
		&& pen.underline == Underline::None
		&& !pen.attrs.contains(Attrs::INVERSE)
}

/// `color` as a CSS hex color.
fn hex(Rgb8([red, green, blue]): Rgb8) -> String {
	format!("#{red:02x}{green:02x}{blue:02x}")
}

/// Appends `text` to `out` with the characters HTML gives meaning escaped.
fn escape_html(text: &str, out: &mut String) {
	for ch in text.chars() {
		match ch {
			'&' => out.push_str("&amp;"),
			'<' => out.push_str("&lt;"),
			'>' => out.push_str("&gt;"),
			'"' => out.push_str("&quot;"),
			ch => out.push(ch),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A `cols`×`rows` screen that was fed `bytes`.
	fn fed(cols: u16, rows: u16, bytes: &[u8]) -> Screen {
		let mut screen = Screen::new(cols, rows);
		screen.feed(bytes);
		screen
	}

	/// A surface containing main text and dock text that captures must omit.
	fn surfaced(mode: &str) -> Screen {
		let mut screen =
			Screen::with_config(20, 5, crate::Config { surfaces: true, ..crate::Config::default() });
		screen.feed(b"grid\r\n");
		let open = serde_json::json!({"id": "s1", "mode": mode});
		let frame = serde_json::json!({"sf": "s1", "s": 1, "ops": [
			["add", "main", "s1", null, {"id": "main", "k": "col", "c": [
				{"id": "text", "k": "text", "p": {"text": "surface <&>\nsecond"}}
			]}],
			["add", "dock", "s1", null, {"id": "dock", "k": "col", "c": [
				{"id": "dock_text", "k": "text", "p": {"text": "not captured"}}
			]}]
		]});
		screen.feed(format!("\x1b_tsp;o;{open}\x1b\\").as_bytes());
		screen.feed(format!("\x1b_tsp;f;{frame}\x1b\\").as_bytes());
		screen
	}

	#[test]
	fn inline_surface_text_is_opt_in_and_html_escaped() {
		let screen = surfaced("inline");
		let plain = screen.capture(CaptureFormat::Text, Capture::default());
		assert_eq!(plain, "grid\n");
		let what = Capture { surfaces: true, ..Capture::default() };
		assert_eq!(screen.capture(CaptureFormat::Text, what), "grid\nsurface <&>\nsecond\n");
		let html = screen.capture(CaptureFormat::Html, what);
		assert!(html.contains("grid\nsurface &lt;&amp;&gt;\nsecond\n"), "{html}");
		assert!(!html.contains("not captured"));
		assert_eq!(
			screen.capture(CaptureFormat::Ansi, what),
			screen.capture(CaptureFormat::Ansi, Capture::default()),
		);
	}

	#[test]
	fn screen_surface_replaces_the_grid_only_when_requested() {
		let screen = surfaced("screen");
		let what = Capture { surfaces: true, ..Capture::default() };
		assert_eq!(screen.capture(CaptureFormat::Text, what), "surface <&>\nsecond\n");
		let html = screen.capture(CaptureFormat::Html, what);
		assert!(html.contains(">surface &lt;&amp;&gt;\nsecond\n</pre>"), "{html}");
		assert!(!html.contains("grid"));
		assert_eq!(screen.capture(CaptureFormat::Text, Capture::default()), "grid\n");
		assert_eq!(
			screen.capture(CaptureFormat::Ansi, what),
			screen.capture(CaptureFormat::Ansi, Capture::default()),
		);
	}

	#[test]
	fn text_trims_blanks_and_the_empty_rows_below() {
		let screen = fed(20, 5, b"one  \r\n\r\ntwo\r\n");
		assert_eq!(screen.capture(CaptureFormat::Text, crate::Capture::default()), "one\n\ntwo\n");
	}

	#[test]
	fn wrapped_rows_join_into_one_line() {
		let screen = fed(5, 4, b"abcdefgh\r\nx");
		assert_eq!(screen.capture(CaptureFormat::Text, crate::Capture::default()), "abcdefgh\nx\n");
	}

	#[test]
	fn the_scrollback_is_only_captured_when_asked() {
		let screen = fed(10, 2, b"line 1\r\nline 2\r\nline 3\r\nline 4");
		assert_eq!(
			screen.capture(CaptureFormat::Text, crate::Capture::default()),
			"line 3\nline 4\n"
		);
		assert_eq!(
			screen
				.capture(CaptureFormat::Text, crate::Capture { scrollback: true, surfaces: false },),
			"line 1\nline 2\nline 3\nline 4\n"
		);
	}

	#[test]
	fn wide_characters_are_written_once() {
		let screen = fed(10, 2, "日本x".as_bytes());
		assert_eq!(screen.capture(CaptureFormat::Text, crate::Capture::default()), "日本x\n");
		assert!(
			screen
				.capture(CaptureFormat::Html, crate::Capture::default())
				.contains(">日本x\n</pre>")
		);
		assert_eq!(screen.capture(CaptureFormat::Ansi, crate::Capture::default()), "日本x\n");
	}

	#[test]
	fn html_escapes_markup_and_quotes() {
		let screen = fed(40, 2, b"<b>&\"x\"</b>");
		let html = screen.capture(CaptureFormat::Html, crate::Capture::default());
		assert!(html.contains("&lt;b&gt;&amp;&quot;x&quot;&lt;/b&gt;"), "{html}");
		assert!(!html.contains("<b>"), "{html}");
	}

	#[test]
	fn html_styles_attributes_and_swaps_inverse_colors() {
		let screen = fed(40, 2, b"\x1b[1;3;4mB\x1b[m \x1b[7mI\x1b[m \x1b[31mR\x1b[m plain");
		let base = screen.resolve(&Pen::default(), false);
		let red = screen
			.resolve(&Pen { fg: Color::Indexed(1), ..Pen::default() }, false)
			.fg;
		let html = screen.capture(CaptureFormat::Html, crate::Capture::default());
		assert!(
			html.contains(
				"<span style=\"font-weight:bold;font-style:italic;text-decoration:underline;\">B</\
				 span>"
			),
			"{html}"
		);
		let inverse = format!(
			"<span style=\"color:{};background-color:{};\">I</span>",
			hex(base.bg),
			hex(base.fg)
		);
		assert!(html.contains(&inverse), "{html}");
		assert!(html.contains(&format!("<span style=\"color:{};\">R</span>", hex(red))), "{html}");
		assert!(html.contains("</span> plain\n</pre>"), "{html}");
	}

	#[test]
	fn ansi_re_encodes_the_pens_and_resets_each_line() {
		let screen = fed(40, 3, b"\x1b[1;31mhot\r\ncold\x1b[m ok");
		assert_eq!(
			screen.capture(CaptureFormat::Ansi, crate::Capture::default()),
			"\x1b[0;1;38;5;1mhot\x1b[m\n\x1b[0;1;38;5;1mcold\x1b[m ok\n"
		);
	}
}
