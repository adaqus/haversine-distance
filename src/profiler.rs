use std::{
    arch::x86_64::{_mm_lfence, _rdtsc},
    mem::MaybeUninit,
    thread,
    time::{Duration, Instant},
};

thread_local! {
    pub static PROFILE_STACK: std::cell::RefCell<ProfileStack> = const { std::cell::RefCell::new(ProfileStack::new()) };
    pub static PROFILE_LOG: std::cell::RefCell<Vec<Measurement>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub type FnName = &'static str;

pub struct ProfileStack {
    pub index: usize,
    pub stack: [MaybeUninit<FnName>; 256],
}

impl ProfileStack {
    pub const fn new() -> Self {
        Self {
            index: 0,
            stack: [MaybeUninit::uninit(); 256],
        }
    }

    pub fn push(&mut self, name: FnName) {
        if self.index < self.stack.len() {
            self.stack[self.index] = MaybeUninit::new(name);
            self.index += 1;
        } else {
            panic!("Profile stack overflow");
        }
    }

    pub fn pop(&mut self) -> Option<FnName> {
        if self.index > 0 {
            self.index -= 1;
            let name = unsafe { self.stack[self.index].assume_init() };
            Some(name)
        } else {
            None
        }
    }

    pub fn last(&self) -> Option<FnName> {
        if self.index > 0 {
            Some(unsafe { self.stack[self.index - 1].assume_init() })
        } else {
            None
        }
    }
}

pub struct Guard {
    pub name: &'static str,
    pub start: u64,
    pub end: u64,
}

pub struct Measurement {
    pub name: &'static str,
    pub parent_name: Option<&'static str>,
    pub delta: u64,
}

impl Measurement {
    pub fn new(name: &'static str, parent_name: Option<&'static str>, delta: u64) -> Self {
        Self {
            name,
            parent_name,
            delta,
        }
    }
}

impl Guard {
    pub fn new(name: &'static str) -> Self {
        let start = read_tsc();
        Self {
            name,
            start,
            end: 0,
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.end = read_tsc();
        let cpu_ticks = self.end.wrapping_sub(self.start);

        PROFILE_STACK.with(|stack| {
            let mut stack_b = stack.borrow_mut();
            // Remove this stack frame from the stack
            let _ = stack_b.pop();

            let parent_name = stack_b.last();

            let measurement = Measurement::new(self.name, parent_name, cpu_ticks);
            PROFILE_LOG.with(|log| {
                log.borrow_mut().push(measurement);
            });
        });
    }
}

#[inline]
pub fn read_tsc() -> u64 {
    unsafe {
        _mm_lfence();
        let tsc = _rdtsc();
        _mm_lfence();
        tsc
    }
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

pub fn print_profiler_report() {
    println!("\nProfiler report:");
    PROFILE_LOG.with(|log| {
        print_tree(log);
    });
}

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

const SEP: &str = "/";

#[derive(Default)]
struct Node<'a> {
    total: u64,
    calls: u64,
    children: Vec<&'a str>,
}

pub fn print_tree(log: &RefCell<Vec<Measurement>>) {
    let log = log.borrow();

    // Same path measured N times -> one node with summed time and N calls.
    let mut nodes: HashMap<&str, Node> = HashMap::new();
    for m in log.iter() {
        let n = nodes.entry(m.name).or_default();
        n.total += m.delta;
        n.calls += 1;
    }

    let mut edges: HashSet<(&str, &str)> = HashSet::new();
    let mut roots: Vec<&str> = Vec::new();
    for m in log.iter() {
        match m.parent_name {
            Some(p) if nodes.contains_key(p) => {
                if edges.insert((p, m.name)) {
                    nodes.get_mut(p).unwrap().children.push(m.name);
                }
            }
            _ => {
                if !roots.contains(&m.name) {
                    roots.push(m.name);
                }
            }
        }
    }

    let totals: HashMap<&str, u64> = nodes.iter().map(|(k, v)| (*k, v.total)).collect();
    for node in nodes.values_mut() {
        node.children.sort_by_key(|c| Reverse(totals[c]));
    }
    roots.sort_by_key(|r| Reverse(totals[r]));

    let tsc_hz = tsc_frequency_calibrated();

    for root in roots {
        print_node(root, &nodes, "", None, None, tsc_hz);
    }
}

fn label(path: &str) -> &str {
    path.rsplit(SEP).next().unwrap_or(path)
}

fn print_node(
    path: &str,
    nodes: &HashMap<&str, Node>,
    prefix: &str,
    last: Option<bool>,
    parent_total: Option<u64>,
    tsc_hz: u64,
) {
    let (connector, child_prefix) = match last {
        None => ("", String::new()),
        Some(true) => ("└── ", format!("{prefix}    ")),
        Some(false) => ("├── ", format!("{prefix}│   ")),
    };

    let node = &nodes[path];
    let child_sum: u64 = node.children.iter().map(|c| nodes[c].total).sum();
    let self_time = node.total.saturating_sub(child_sum);
    let pct = parent_total
        .filter(|&t| t > 0)
        .map(|t| format!(" ({:.1}%)", node.total as f64 * 100.0 / t as f64))
        .unwrap_or_default();

    println!(
        "{prefix}{connector}{}  total={}ms self={}ms calls={}{pct}",
        label(path),
        ticks_to_ns(node.total, tsc_hz) / 1_000_000,
        ticks_to_ns(self_time, tsc_hz) / 1_000_000,
        node.calls
    );

    let n = node.children.len();
    for (i, child) in node.children.iter().enumerate() {
        print_node(
            child,
            nodes,
            &child_prefix,
            Some(i + 1 == n),
            Some(node.total),
            tsc_hz,
        );
    }
}
