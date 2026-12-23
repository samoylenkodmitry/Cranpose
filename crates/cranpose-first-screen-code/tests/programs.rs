// Random programs, each compared with itself after its branches moved.

mod common;

use std::fmt::Write;

use common::moved;

const PROGRAMS: u64 = 300;

const TYPES: [(&str, &[&str]); 3] = [
    ("i32", &["$a", "$b", "$c"]),
    ("i64", &["$d", "$e"]),
    ("f64", &["$f"]),
];

struct Label {
    name: String,
    // The type of the value with which a jump to it leaves.
    value: Option<usize>,
}

struct Writer {
    random: u64,
    labels: Vec<Label>,
    named: usize,
    // How many programs' functions come before this one, which it may call.
    callees: usize,
}

impl Writer {
    fn pick(&mut self, count: usize) -> usize {
        self.random = self.random.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = (self.random ^ (self.random >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((mixed ^ (mixed >> 31)) % count as u64).expect("less than `count`")
    }

    fn local(&mut self, ty: usize) -> &'static str {
        let names = TYPES[ty].1;
        names[self.pick(names.len())]
    }

    fn label(&mut self, value: Option<usize>) -> String {
        self.named += 1;
        let name = format!("$l{}", self.named);
        self.labels.push(Label {
            name: name.clone(),
            value,
        });
        name
    }

    fn jump(&mut self, value: Option<usize>) -> Option<String> {
        let fitting: Vec<usize> = (0..self.labels.len())
            .filter(|&at| self.labels[at].value == value)
            .collect();
        if fitting.is_empty() {
            return None;
        }
        let at = fitting[self.pick(fitting.len())];
        Some(self.labels[at].name.clone())
    }

    // An expression of type `ty`, in folded form.
    fn value(&mut self, ty: usize, depth: usize) -> String {
        let name = TYPES[ty].0;
        if depth == 0 || self.pick(5) == 0 {
            return match self.pick(3) {
                0 => format!("({name}.const {})", self.pick(9)),
                _ => format!("(local.get {})", self.local(ty)),
            };
        }
        match self.pick(8) {
            0 => {
                let (test, then, other) = (
                    self.value(0, depth - 1),
                    self.value(ty, depth - 1),
                    self.value(ty, depth - 1),
                );
                format!("(if (result {name}) {test} (then {then}) (else {other}))")
            }
            1 => {
                let label = self.label(Some(ty));
                let (body, value) = (self.statements(depth - 1), self.value(ty, depth - 1));
                self.labels.pop();
                format!("(block {label} (result {name}) {body} {value})")
            }
            2 => match self.jump(Some(ty)) {
                Some(label) => format!(
                    "(br_if {label} {} {})",
                    self.value(ty, depth - 1),
                    self.value(0, depth - 1)
                ),
                None => self.value(ty, depth - 1),
            },
            3 if ty == 0 => format!(
                "(i32.load (i32.and {} (i32.const 28)))",
                self.value(0, depth - 1)
            ),
            4 if ty == 0 => {
                let of = self.pick(3);
                format!(
                    "({}.lt{} {} {})",
                    TYPES[of].0,
                    ["_s", "_u", ""][of],
                    self.value(of, depth - 1),
                    self.value(of, depth - 1)
                )
            }
            5 if ty == 1 && self.callees > 0 => {
                format!(
                    "(call $f{} {} {})",
                    self.pick(self.callees),
                    self.value(0, depth - 1),
                    self.value(0, depth - 1)
                )
            }
            other => {
                let op = ["add", "sub", "mul"][other % 3];
                format!(
                    "({name}.{op} {} {})",
                    self.value(ty, depth - 1),
                    self.value(ty, depth - 1)
                )
            }
        }
    }

    fn statements(&mut self, depth: usize) -> String {
        let count = 1 + self.pick(4);
        (0..count).map(|_| self.statement(depth)).collect()
    }

    fn statement(&mut self, depth: usize) -> String {
        let ty = self.pick(3);
        if depth == 0 {
            return format!("(local.set {} {})", self.local(ty), self.value(ty, 1));
        }
        match self.pick(11) {
            0 | 1 => {
                let test = self.value(0, 1);
                let (then, other) = (self.statements(depth - 1), self.statements(depth - 1));
                format!("(if {test} (then {then}) (else {other}))")
            }
            2 | 3 => {
                let test = self.value(0, 1);
                format!("(if {test} (then {}))", self.statements(depth - 1))
            }
            4 => {
                let label = self.label(None);
                let body = self.statements(depth - 1);
                self.labels.pop();
                format!("(block {label} {body})")
            }
            5 => {
                // Every way round the loop burns fuel, so each program ends.
                let label = self.label(None);
                let body = self.statements(depth - 1);
                self.labels.pop();
                format!(
                    "(loop {label} (if (i32.eqz (global.get $fuel)) (then (unreachable)))
                    (global.set $fuel (i32.sub (global.get $fuel) (i32.const 1))) {body})"
                )
            }
            6 => {
                let value = self.value(0, 2);
                let targets: Vec<String> = (0..2 + self.pick(3))
                    .filter_map(|_| self.jump(None))
                    .collect();
                if targets.is_empty() {
                    format!("(drop {value})")
                } else {
                    format!("(br_table {} {value})", targets.join(" "))
                }
            }
            7 => match self.jump(None) {
                Some(label) => format!("(br_if {label} {})", self.value(0, 1)),
                None => format!("(return {})", self.value(1, 1)),
            },
            8 if self.pick(3) == 0 => format!("(return {})", self.value(1, 2)),
            9 => {
                let (at, value) = (self.value(0, 1), self.value(0, 2));
                format!("(i32.store (i32.and {at} (i32.const 28)) {value})")
            }
            10 => {
                // A block with two results, one of them left by a jump.
                self.named += 1;
                let label = format!("$l{}", self.named);
                let (test, jumped, left) = (
                    self.value(0, 1),
                    self.statements(depth - 1),
                    self.statements(depth - 1),
                );
                format!("(block {label} (result i32 f64) (if {test} (then {jumped} (br {label} (i32.const 3) (local.get $f))))
                    {left} (local.get $a) (f64.const 4)) (local.set $f) (local.set $c)")
            }
            _ => format!("(local.set {} {})", self.local(ty), self.value(ty, depth)),
        }
    }

    // Mixes the end of some locals into the memory, where a lost one shows.
    fn digest(&mut self) -> String {
        let as_i64 = [
            "i64.extend_i32_s",
            "i64.mul (i64.const 1)",
            "i64.reinterpret_f64",
        ];
        let mut all = String::from("(i64.load (i32.const 32))");
        for (names, cast) in TYPES.iter().map(|ty| ty.1).zip(as_i64) {
            for name in names {
                if self.pick(3) > 0 {
                    all = format!(
                        "(i64.add (i64.rotl {all} (i64.const 7)) ({cast} (local.get {name})))"
                    );
                }
            }
        }
        format!("(i64.store (i32.const 32) {all})")
    }
}

fn program(seed: u64) -> String {
    let mut writer = Writer {
        random: seed,
        labels: Vec::new(),
        named: 0,
        callees: 0,
    };
    let mut text = String::from(
        "(module (memory (export \"memory\") 1) (global $fuel (mut i32) (i32.const 0))\n",
    );
    for index in 0..3 {
        writer.callees = index;
        let body = writer.statements(3);
        let (export, start) = if index == 2 {
            ("(export \"run\")", "(global.set $fuel (i32.const 60))")
        } else {
            ("", "")
        };
        let (value, digest) = (writer.value(1, 2), writer.digest());
        writeln!(
            text,
            "(func $f{index} {export} (param $a i32) (param $b i32) (result i64) (local $c i32) (local $d i64) (local $e i64) (local $f f64)
             {start} {body} {digest} {value})"
        )
        .expect("it writes");
    }
    text.push(')');
    text
}

#[test]
fn a_program_with_its_branches_moved_does_the_same() {
    let mut branches = 0;
    for seed in 0..PROGRAMS {
        let text = program(seed);
        let wasm =
            wat::parse_str(&text).unwrap_or_else(|error| panic!("program {seed}: {error}\n{text}"));
        branches += moved(&wasm, &[(0, 0), (1, 0)]).branches;
    }
    assert!(branches > 500, "{branches} branches moved");
}
