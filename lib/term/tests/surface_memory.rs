//! What a surface document keeps on the heap follows what its nodes hold.

use std::{
	alloc::{GlobalAlloc, Layout, System},
	fmt::Write as _,
	sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

use stencil_term::{Capture, CaptureFormat, Config, Screen};

static HEAP: AtomicUsize = AtomicUsize::new(0);

struct Counting;

// SAFETY: every call forwards to `System` with the caller's arguments.
unsafe impl GlobalAlloc for Counting {
	unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
		HEAP.fetch_add(layout.size(), Relaxed);
		// SAFETY: forwarded unchanged.
		unsafe { System.alloc(layout) }
	}

	unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
		HEAP.fetch_sub(layout.size(), Relaxed);
		// SAFETY: forwarded unchanged.
		unsafe { System.dealloc(ptr, layout) }
	}
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const NODES: usize = 500;

/// `{"text":…,"k1":1,…}` with `keys` entries.
fn object(node: usize, keys: usize) -> String {
	let mut out = format!("{{\"text\":\"node {node}\"");
	for key in 1..keys {
		write!(out, ",\"k{key}\":1").unwrap();
	}
	out.push('}');
	out
}

/// Heap held by a screen whose surface has `NODES` nodes, each with `props`
/// built by `props`, then given the ops `then` returns for it.
fn retained(props: impl Fn(usize) -> String, then: impl Fn(usize) -> String) -> usize {
	let before = HEAP.load(Relaxed);
	let mut screen = Screen::with_config(40, 10, Config { surfaces: true, ..Config::default() });
	screen.feed(b"\x1b_tsp;o;{\"id\":\"s1\",\"mode\":\"inline\"}\x1b\\");
	screen.feed(
		b"\x1b_tsp;f;{\"sf\":\"s1\",\"s\":1,\"ops\":[[\"add\",\"main\",\"s1\",null,\
		  {\"id\":\"main\",\"k\":\"col\"}]]}\x1b\\",
	);
	for node in 0..NODES {
		let props = props(node);
		let then = then(node);
		let seq = node + 2;
		screen.feed(
			format!(
				"\x1b_tsp;f;{{\"sf\":\"s1\",\"s\":{seq},\"ops\":[[\"add\",\"n{node}\",\"main\",null,\
				 {{\"id\":\"n{node}\",\"k\":\"text\",\"p\":{props}}}]{then}]}}\x1b\\"
			)
			.as_bytes(),
		);
	}
	let shown = screen.capture(CaptureFormat::Text, Capture { scrollback: true, surfaces: true });
	assert!(shown.contains(&format!("node {}", NODES - 1)), "the nodes were not added: {shown}");
	drop(shown);
	HEAP.load(Relaxed) - before
}

/// A map entry is over 100 bytes, so six fewer entries must show as at least
/// this much less heap per node.
const SIX_ENTRIES: usize = 500;

#[test]
fn a_node_keeps_heap_for_the_props_it_holds() {
	let none = |_| String::new();
	let full = retained(|n| object(n, 14), none);
	let nested_full =
		retained(|n| format!("{{\"text\":\"node {n}\",\"meta\":{}}}", object(n, 14)), none);
	let saved = [
		("added", full, retained(|n| object(n, 8), none)),
		(
			"nested",
			nested_full,
			retained(|n| format!("{{\"text\":\"node {n}\",\"meta\":{}}}", object(n, 8)), none),
		),
		(
			"first text",
			full,
			retained(
				|_| r#"{"k1":1,"k2":1,"k3":1,"k4":1,"k5":1,"k6":1,"k7":1}"#.to_owned(),
				|n| format!(",[\"text\",\"n{n}\",\"replace\",\"node {n}\"]"),
			),
		),
		("set", full, retained(|n| object(n, 7), |n| format!(",[\"set\",\"n{n}\",{{\"late\":1}}]"))),
	]
	.map(|(name, full, partial)| (name, full.saturating_sub(partial) / NODES));
	let padded: Vec<_> = saved
		.iter()
		.filter(|(_, per_node)| *per_node < SIX_ENTRIES)
		.collect();
	assert!(padded.is_empty(), "heap saved per node by six fewer props: {padded:?}");
}
