//! Plain-text capture across packed pages and the live grid.

use stencil_term::{Capture, CaptureFormat, CommandOutput, Config, Marker, Screen};

#[test]
fn the_last_output_with_text_is_found_past_empty_ones() {
	let command =
		|output: &str| format!("\x1b]133;A\x07$ c\r\n\x1b]133;C\x07{output}\x1b]133;D;0\x07");
	let mut screen = Screen::new(20, 4);
	for output in ["old\r\n", "one\r\ntwo\r\n", "\r\n", ""] {
		screen.feed(command(output).as_bytes());
	}
	screen.feed(b"\x1b]133;A\x07$ ");
	assert_eq!(
		screen
			.command_output(CommandOutput::LastNonEmpty)
			.as_deref(),
		Some("one\ntwo")
	);
}

/// `source` restored from its snapshot: every history page packed.
fn packed(source: &Screen, config: Config) -> Screen {
	let mut screen = Screen::restore(&source.save(), config).expect("screen");
	screen
		.restore_history(&source.save_history())
		.expect("history");
	screen
}

/// Styled, wrapped, wide and blank rows over several history pages, with an
/// inline surface when `config` allows one.
fn varied(config: Config) -> Screen {
	let mut source = Screen::with_config(8, 3, config);
	source.feed(b"\x1b_tsp;o;{\"id\":\"s1\",\"mode\":\"inline\"}\x1b\\");
	source.feed(b"\x1b_tsp;f;{\"sf\":\"s1\",\"s\":1,\"ops\":[[\"add\",\"main\",\"s1\",null,{\"id\":\"main\",\"k\":\"text\",\"p\":{\"text\":\"on a surface\"}}]]}\x1b\\");
	for i in 0..200 {
		source.feed(
			format!("\x1b[31mrow {i}\x1b[m \r\n\x1b[44mwraps past 界\x1b[m end\r\n\r\n").as_bytes(),
		);
	}
	source
}

#[test]
fn whole_history_reads_leave_cold_pages_packed() {
	let whole = Capture { scrollback: true, surfaces: true };
	type Read = (&'static str, Box<dyn Fn(&mut Screen) -> String>);
	let reads: [Read; 8] = [
		("text", Box::new(move |s| s.capture(CaptureFormat::Text, whole))),
		("html", Box::new(move |s| s.capture(CaptureFormat::Html, whole))),
		("ansi", Box::new(move |s| s.capture(CaptureFormat::Ansi, whole))),
		("scrollback text", Box::new(|s| s.scrollback_text())),
		(
			"copy all",
			Box::new(|s| {
				s.select_all();
				s.selection_text().expect("a selection")
			}),
		),
		("previous prompt", Box::new(|s| s.scroll_to_prompt(-1).to_string())),
		("last output", Box::new(|s| format!("{:?}", s.command_output(CommandOutput::LastNonEmpty)))),
		(
			"previous mark",
			Box::new(|s| {
				s.set_marker(Some(Marker::itext("absent", 1).expect("a marker")));
				s.scroll_to_mark(0, true).to_string()
			}),
		),
	];
	let mut unpacked = Vec::new();
	for surfaces in [false, true] {
		let config = Config { surfaces, ..Config::default() };
		let mut source = varied(config.clone());
		for (name, read) in &reads {
			let mut screen = packed(&source, config.clone());
			let before = screen.history_bytes();
			assert_eq!(read(&mut screen), read(&mut source), "{name}, surfaces {surfaces}");
			if screen.history_bytes() != before {
				unpacked.push((*name, surfaces));
			}
		}
	}
	assert_eq!(unpacked, [], "reads that left pages unpacked");
}

#[test]
fn capturing_scrollback_leaves_cold_pages_packed() {
	let mut source = Screen::new(8, 3);
	let mut expected = String::new();
	for i in 0..511 {
		let row = format!("row {i}");
		source.feed(row.as_bytes());
		source.feed(b" \r\n");
		expected.push_str(&row);
		expected.push('\n');
	}
	source.feed("123456  界e\u{301}\r\n\r\nend".as_bytes());
	let mut screen = Screen::restore(&source.save(), Config::default()).expect("screen");
	screen
		.restore_history(&source.save_history())
		.expect("history");
	let before = screen.history_bytes();
	let what = Capture { scrollback: true, surfaces: false };
	let text = screen.capture(CaptureFormat::Text, what);
	assert_eq!(text, expected + "123456  界e\u{301}\n\nend\n");
	assert_eq!(screen.history_bytes(), before);
}

#[test]
fn a_styled_blank_keeps_its_line_but_plain_trailing_rows_drop_out() {
	let mut screen = Screen::new(8, 6);
	screen.feed(b"top\r\n\r\n\x1b[44m \x1b[m\r\n   ");
	assert_eq!(screen.capture(CaptureFormat::Text, Capture::default()), "top\n\n\n");
}

#[test]
fn a_wrapped_row_at_the_foot_is_a_line() {
	let mut screen = Screen::new(4, 2);
	screen.feed(b"abcde\x1b[T");
	assert_eq!(screen.capture(CaptureFormat::Text, Capture::default()), "\nabcd\n");
}

#[test]
fn a_blank_history_takes_no_output() {
	let mut screen = Screen::new(8, 3);
	screen.feed("\r\n".repeat(5_000).as_bytes());
	let what = Capture { scrollback: true, surfaces: false };
	let text = screen.capture(CaptureFormat::Text, what);
	assert_eq!((text.as_str(), text.capacity()), ("", 0));
}
