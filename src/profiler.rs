use std::{
    arch::x86_64::_rdtsc,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

// ---------------------------------------------------------------------------
// Instrumentation macro
// ---------------------------------------------------------------------------

#[cfg(feature = "profiling")]
macro_rules! profile {
    ($id:expr, $processed_bytes:expr) => {
        static __PROFILE_ANCHOR_ID: ::std::sync::atomic::AtomicUsize =
            ::std::sync::atomic::AtomicUsize::new(0);
        let __profile_anchor_id =
            match __PROFILE_ANCHOR_ID.load(::std::sync::atomic::Ordering::Relaxed) {
                0 => crate::profiler::register_anchor(&__PROFILE_ANCHOR_ID),
                id => id,
            };
        let _guard = crate::profiler::Guard::new(
            __profile_anchor_id,
            concat!(module_path!(), ":", $id),
            $processed_bytes,
        );
    };
}

/// Type-checks the arguments (so variables used only here don't trigger
/// `unused` warnings) but never evaluates them.
#[cfg(not(feature = "profiling"))]
macro_rules! profile {
    ($id:expr, $processed_bytes:expr) => {
        if false {
            let _ = ($id, $processed_bytes);
        }
    };
}

pub(crate) use profile;

// ---------------------------------------------------------------------------
// Timing helpers (always available)
// ---------------------------------------------------------------------------

#[inline(always)]
pub fn read_tsc() -> u64 {
    // No lfence: for function-level timing the reordering error is negligible
    unsafe { _rdtsc() }
}

pub fn tsc_frequency_calibrated() -> u64 {
    let start = Instant::now();
    let tsc_start = read_tsc();

    thread::sleep(Duration::from_millis(200));

    let tsc_end = read_tsc();
    let elapsed = start.elapsed();

    let ticks = tsc_end - tsc_start;

    (ticks as f64 / elapsed.as_secs_f64()) as u64
}

pub fn ticks_to_ns(ticks: u64, tsc_hz: u64) -> u64 {
    assert!(tsc_hz > 0);

    ((ticks as u128 * 1_000_000_000) / tsc_hz as u128) as u64
}

fn ticks_to_ms(ticks: u64, tsc_hz: u64) -> f64 {
    ticks as f64 * 1000.0 / tsc_hz as f64
}

// ---------------------------------------------------------------------------
// Total program time (always available)
// ---------------------------------------------------------------------------

/// TSC value at `begin_profiling`; 0 if it was never called.
static START_TSC: AtomicU64 = AtomicU64::new(0);

pub fn begin_profiling() {
    START_TSC.store(read_tsc(), Ordering::Relaxed);
}

/// Prints the total time since `begin_profiling`, followed by the per-function
/// report when built with `--features profiling`.
pub fn print_profiler_report(tsc_hz: u64) {
    let end_tsc = read_tsc();
    let start_tsc = START_TSC.load(Ordering::Relaxed);
    let wall = if start_tsc != 0 {
        end_tsc.wrapping_sub(start_tsc)
    } else {
        0
    };

    #[cfg(feature = "profiling")]
    imp::print_report(wall, tsc_hz);

    #[cfg(not(feature = "profiling"))]
    println!(
        "\nTotal time: {:.3}ms ({} ticks)",
        ticks_to_ms(wall, tsc_hz),
        wall
    );
}

// ---------------------------------------------------------------------------
// Profiler (only with `--features profiling`)
// ---------------------------------------------------------------------------

#[cfg(feature = "profiling")]
pub use imp::{Guard, register_anchor};

#[cfg(feature = "profiling")]
mod imp {
    use super::{read_tsc, ticks_to_ms};
    use std::{
        cell::RefCell,
        cmp::Reverse,
        sync::atomic::{AtomicUsize, Ordering},
    };

    /// Maximum number of distinct profiled functions.
    pub const MAX_ANCHORS: usize = 1024;
    const ROOT: usize = 0;
    const NONE: usize = usize::MAX;

    /// Global anchor id counter.
    static NEXT_ANCHOR_ID: AtomicUsize = AtomicUsize::new(1);

    thread_local! {
        static PROFILER: RefCell<Profiler> = const { RefCell::new(Profiler::new()) };
    }

    /// Per-function totals, used by the flat view.
    #[derive(Clone, Copy)]
    struct Anchor {
        name: &'static str,
        hits: u64,
        exclusive: u64,
        inclusive: u64,
        processed_bytes: usize,
    }

    impl Anchor {
        const EMPTY: Self = Self {
            name: "",
            hits: 0,
            exclusive: 0,
            inclusive: 0,
            processed_bytes: 0,
        };
    }

    /// Node of the calling context tree (one node per distinct call path)
    struct TreeNode {
        anchor: usize,
        first_child: usize,
        next_sibling: usize,
        hits: u64,
        inclusive: u64,
        processed_bytes: usize,
    }

    impl TreeNode {
        const fn new(anchor: usize, next_sibling: usize) -> Self {
            Self {
                anchor,
                first_child: NONE,
                next_sibling,
                hits: 0,
                inclusive: 0,
                processed_bytes: 0,
            }
        }
    }

    struct Profiler {
        anchors: [Anchor; MAX_ANCHORS],
        nodes: Vec<TreeNode>,
        current_anchor: usize,
        current_node: usize,
    }

    impl Profiler {
        const fn new() -> Self {
            Self {
                anchors: [Anchor::EMPTY; MAX_ANCHORS],
                nodes: Vec::new(),
                current_anchor: ROOT,
                current_node: ROOT,
            }
        }

        #[inline(always)]
        fn child_node(&mut self, parent: usize, anchor: usize) -> usize {
            if self.nodes.is_empty() {
                self.nodes.push(TreeNode::new(ROOT, NONE));
            }

            let mut child = self.nodes[parent].first_child;
            while child != NONE {
                if self.nodes[child].anchor == anchor {
                    return child;
                }
                child = self.nodes[child].next_sibling;
            }

            let id = self.nodes.len();
            let next_sibling = self.nodes[parent].first_child;
            self.nodes.push(TreeNode::new(anchor, next_sibling));
            self.nodes[parent].first_child = id;
            id
        }

        fn children_sorted(&self, node: usize) -> Vec<usize> {
            let mut children = Vec::new();
            let mut child = self.nodes.get(node).map_or(NONE, |n| n.first_child);
            while child != NONE {
                children.push(child);
                child = self.nodes[child].next_sibling;
            }
            children.sort_by_key(|&c| Reverse(self.nodes[c].inclusive));
            children
        }
    }

    pub fn register_anchor(slot: &AtomicUsize) -> usize {
        let new_id = NEXT_ANCHOR_ID.fetch_add(1, Ordering::Relaxed);
        assert!(
            new_id < MAX_ANCHORS,
            "Too many profiled functions (max {})",
            MAX_ANCHORS - 1
        );
        match slot.compare_exchange(0, new_id, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => new_id,
            Err(existing) => existing,
        }
    }

    pub struct Guard {
        anchor: usize,
        parent_anchor: usize,
        old_inclusive: u64,
        node: usize,
        parent_node: usize,
        start: u64,
        processed_bytes: usize,
    }

    impl Guard {
        #[inline(always)]
        pub fn new(anchor: usize, name: &'static str, processed_bytes: usize) -> Self {
            let (parent_anchor, old_inclusive, node, parent_node) =
                PROFILER.with_borrow_mut(|p| {
                    let parent_anchor = std::mem::replace(&mut p.current_anchor, anchor);
                    let parent_node = p.current_node;
                    let node = p.child_node(parent_node, anchor);
                    p.current_node = node;

                    let a = &mut p.anchors[anchor];
                    a.name = name;
                    (parent_anchor, a.inclusive, node, parent_node)
                });

            Self {
                anchor,
                parent_anchor,
                old_inclusive,
                node,
                parent_node,
                // Minimize overhead of initializing the guard
                start: read_tsc(),
                processed_bytes,
            }
        }
    }

    impl Drop for Guard {
        #[inline(always)]
        fn drop(&mut self) {
            let elapsed = read_tsc().wrapping_sub(self.start);

            PROFILER.with_borrow_mut(|p| {
                p.current_anchor = self.parent_anchor;
                p.current_node = self.parent_node;

                let parent = &mut p.anchors[self.parent_anchor];
                parent.exclusive = parent.exclusive.wrapping_sub(elapsed);

                let a = &mut p.anchors[self.anchor];
                a.exclusive = a.exclusive.wrapping_add(elapsed);

                a.inclusive = self.old_inclusive + elapsed;
                a.hits += 1;
                a.processed_bytes += self.processed_bytes;

                let n = &mut p.nodes[self.node];
                n.inclusive += elapsed;
                n.hits += 1;
                n.processed_bytes += self.processed_bytes;
            });
        }
    }

    fn pct(part: u64, total: u64) -> f64 {
        if total == 0 {
            0.0
        } else {
            part as f64 * 100.0 / total as f64
        }
    }

    /// Formats processed data size and bandwidth, or an empty string if no bytes were reported.
    fn throughput(bytes: usize, ticks: u64, tsc_hz: u64) -> String {
        if bytes == 0 || ticks == 0 {
            return String::new();
        }
        const MB: f64 = 1024.0 * 1024.0;
        const GB: f64 = MB * 1024.0;
        let secs = ticks as f64 / tsc_hz as f64;
        let bytes = bytes as f64;
        format!("  {:.3}MB at {:.2}GB/s", bytes / MB, bytes / GB / secs)
    }

    fn display_name(name: &str) -> &str {
        name.split_once("::").map_or(name, |(_, rest)| rest)
    }

    /// `wall` is the time since `begin_profiling` (0 if it was never called).
    pub(super) fn print_report(wall: u64, tsc_hz: u64) {
        PROFILER.with_borrow(|p| {
            let roots = p.children_sorted(ROOT);
            let profiled: u64 = roots.iter().map(|&r| p.nodes[r].inclusive).sum();
            let total = wall.max(profiled);

            println!(
                "\nProfiler report (total {:.3}ms, {} ticks)",
                ticks_to_ms(total, tsc_hz),
                total
            );

            println!("\nCall tree:");
            for root in roots {
                print_tree_node(p, root, "", None, total, tsc_hz);
            }

            println!("\nFlat profile:");
            println!(
                "{:>12} {:>7} {:>12} {:>7} {:>10}  function",
                "self ms", "self %", "total ms", "total %", "calls"
            );
            let mut anchors: Vec<&Anchor> =
                p.anchors[1..].iter().filter(|a| a.hits > 0).collect();
            anchors.sort_by_key(|a| Reverse(a.exclusive));
            for a in anchors {
                println!(
                    "{:>12.3} {:>6.2}% {:>12.3} {:>6.2}% {:>10}  {}{}",
                    ticks_to_ms(a.exclusive, tsc_hz),
                    pct(a.exclusive, total),
                    ticks_to_ms(a.inclusive, tsc_hz),
                    pct(a.inclusive, total),
                    a.hits,
                    display_name(a.name),
                    throughput(a.processed_bytes, a.inclusive, tsc_hz)
                );
            }
            let unprofiled = total - profiled;
            println!(
                "{:>12.3} {:>6.2}% {:>12} {:>7} {:>10}  (outside profiled functions)",
                ticks_to_ms(unprofiled, tsc_hz),
                pct(unprofiled, total),
                "",
                "",
                ""
            );
        });
    }

    fn print_tree_node(
        p: &Profiler,
        node_id: usize,
        prefix: &str,
        last: Option<bool>,
        total: u64,
        tsc_hz: u64,
    ) {
        let (connector, child_prefix) = match last {
            None => ("", String::new()),
            Some(true) => ("└── ", format!("{prefix}    ")),
            Some(false) => ("├── ", format!("{prefix}│   ")),
        };

        let node = &p.nodes[node_id];
        let children = p.children_sorted(node_id);
        let child_sum: u64 = children.iter().map(|&c| p.nodes[c].inclusive).sum();
        // Children run strictly inside the parent's measured window, so this cannot underflow.
        let self_time = node.inclusive - child_sum;

        println!(
            "{prefix}{connector}{}  total={:.3}ms ({:.2}%) self={:.3}ms calls={}{}",
            display_name(p.anchors[node.anchor].name),
            ticks_to_ms(node.inclusive, tsc_hz),
            pct(node.inclusive, total),
            ticks_to_ms(self_time, tsc_hz),
            node.hits,
            throughput(node.processed_bytes, node.inclusive, tsc_hz)
        );

        let n = children.len();
        for (i, &child) in children.iter().enumerate() {
            print_tree_node(p, child, &child_prefix, Some(i + 1 == n), total, tsc_hz);
        }
    }
}
