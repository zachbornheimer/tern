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
		if i % 20 == 0 {
			source.feed(b"\x1b]133;D;0\x07\x1b]133;A\x07$ c\r\n\x1b]133;C\x07");
		}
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
	let reads: [Read; 11] = [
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
		("command text", Box::new(|s| format!("{:?}", s.command_text(-5)))),
		("last command output", Box::new(|s| format!("{:?}", s.last_command_output()))),
		(
			"select output",
			Box::new(|s| {
				assert!(s.select_command_output_range(-5));
				s.selection_text().expect("a selection")
			}),
		),
		(
			"previous mark",
			Box::new(|s| {
				s.set_marker(Some(Marker::itext("absent", 1).expect("a marker")));
				s.scroll_to_mark(0, true).to_string()
			}),
		),
	];
	let mut unpacked = Vec::new();
	// The short scrollback has dropped lines off its oldest page.
	for (surfaces, scrollback_lines) in [(false, 10_000), (true, 10_000), (false, 700)] {
		let config = Config { surfaces, scrollback_lines, ..Config::default() };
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
fn command_reads_past_a_trimmed_front_page_leave_cold_pages_packed() {
	let config = Config { scrollback_lines: 500, ..Config::default() };
	let mut source = Screen::with_config(8, 3, config.clone());
	for i in 0..400 {
		source.feed(
			format!("\x1b]133;A\x07$ c\r\n\x1b]133;C\x07out {i}\r\nmore\r\n\x1b]133;D;0\x07")
				.as_bytes(),
		);
	}
	// One output long enough to span pages, then an empty one.
	source.feed(b"\x1b]133;A\x07$ c\r\n\x1b]133;C\x07");
	for i in 0..300 {
		source.feed(format!("long {i}\r\n").as_bytes());
	}
	source
		.feed(b"\x1b]133;D;0\x07\x1b]133;A\x07$ c\r\n\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;A\x07$ ");
	type Read = (&'static str, fn(&mut Screen) -> String);
	let reads: [Read; 3] = [
		("last output", |s| format!("{:?}", s.last_command_output())),
		("output selection", |s| s.select_command_output_range(-100).to_string()),
		("command text", |s| format!("{:?}", s.command_text(-303))),
	];
	let mut unpacked = Vec::new();
	for (name, read) in reads {
		let mut screen = packed(&source, config.clone());
		// A command is read where it is drawn, its prompt's page open.
		assert!(screen.command_at(-303).is_some());
		let before = screen.history_bytes();
		assert_eq!(read(&mut screen), read(&mut source), "{name}");
		if screen.history_bytes() != before {
			unpacked.push(name);
		}
	}
	assert_eq!(unpacked, [] as [&str; 0], "reads that left pages unpacked");
}

#[test]
fn selecting_in_a_long_wrapped_line_leaves_cold_pages_packed() {
	let mut source = Screen::new(8, 3);
	source.feed("abcdefgh".repeat(1200).as_bytes());
	source.feed(b"\r\n\r\n\r\n\r\n");
	type Select = (&'static str, fn(&mut Screen));
	let selects: [Select; 2] =
		[("word", |s| s.select_word_range((-600, 3))), ("line", |s| s.select_line_range(-600))];
	let mut unpacked = Vec::new();
	for (name, select) in selects {
		let mut screen = packed(&source, Config::default());
		// Hovering the clicked row unpacks its own page first.
		let _ = screen.url_at_range(-600, 3);
		let before = screen.history_bytes();
		select(&mut screen);
		if screen.history_bytes() != before {
			unpacked.push(name);
		}
		select(&mut source);
		assert!(screen.has_selection(), "{name}");
		assert_eq!(screen.selection_text(), source.selection_text(), "{name}");
	}
	assert_eq!(unpacked, [] as [&str; 0], "selections that left pages unpacked");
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
