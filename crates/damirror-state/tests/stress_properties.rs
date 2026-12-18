//! Deterministic property-based stress tests for `damirror-state`:
//! verifies ChangeSet invertibility, associativity/composition, ChangeDesc position
//! mapping monotonicity, RangeSet mapping invariants, and grapheme stepping across
//! hundreds of randomized multi-edit Unicode documents.

use damirror_state::{
    Assoc, ChangeSet, ChangeSpec, RangeEntry, RangeSet, Text,
};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, max: usize) -> usize {
        if max == 0 {
            0
        } else {
            (self.next() as usize) % max
        }
    }
}

const TOKENS: &[&str] = &[
    "",
    "a",
    "hello",
    " ",
    "\n",
    "\r\n",
    "W",
    "i",
    "中",
    "日本語",
    "😀",
    "👨‍👩‍👧‍👦",
    "e\u{0301}",
    "`code`",
    "= Heading\n",
];

fn random_char_boundary(doc: &Text, rng: &mut Rng) -> usize {
    if doc.is_empty() {
        return 0;
    }
    let ch = rng.range(doc.len_chars() + 1);
    doc.rope().char_to_byte(ch)
}

fn random_change_set(doc: &Text, rng: &mut Rng) -> ChangeSet {
    let edit_count = 1 + rng.range(4);
    let mut cuts = Vec::with_capacity(edit_count * 2);
    for _ in 0..(edit_count * 2) {
        cuts.push(random_char_boundary(doc, rng));
    }
    cuts.sort_unstable();

    let mut specs = Vec::with_capacity(edit_count);
    for pair in cuts.chunks_exact(2) {
        let from = pair[0];
        let to = pair[1];
        let insert = TOKENS[rng.range(TOKENS.len())];
        specs.push(ChangeSpec::replace(from..to, insert));
    }
    ChangeSet::from_specs(doc.len_bytes(), specs).expect("non-overlapping char-boundary specs")
}

#[test]
fn stress_changeset_invert_compose_and_map_pos_500_rounds() {
    let mut rng = Rng(0xD4_11_08_C0_DE_5E_ED);
    let mut doc = Text::from("= Title\nHello 👨‍👩‍👧‍👦 world\r\n日本語 e\u{0301}\n");

    let mut ranges = RangeSet::of([
        RangeEntry::new(0, 7, 1u32),
        RangeEntry::point(8, 1, 2u32),
        RangeEntry::new(8, doc.len_bytes().min(20), 3u32),
    ]);

    for round in 0..500 {
        let c1 = random_change_set(&doc, &mut rng);
        let d1 = c1.apply(&doc).unwrap();
        let inv1 = c1.invert(&doc).unwrap();
        assert_eq!(
            inv1.apply(&d1).unwrap(),
            doc,
            "invert failed at round {round}"
        );

        let c2 = random_change_set(&d1, &mut rng);
        let d2 = c2.apply(&d1).unwrap();
        let composed = c1.compose(&c2).unwrap();
        assert_eq!(
            composed.apply(&doc).unwrap(),
            d2,
            "compose failed at round {round}"
        );
        assert_eq!(
            composed.invert(&doc).unwrap().apply(&d2).unwrap(),
            doc,
            "composed invert failed at round {round}"
        );

        // Verify map_pos monotonicity for both Before and After.
        let desc = composed.desc();
        for assoc in [Assoc::Before, Assoc::After] {
            let mut prev = 0usize;
            for step in 0..=16 {
                let pos = (doc.len_bytes() * step) / 16;
                let mapped = desc.map_pos(pos, assoc);
                assert!(
                    mapped >= prev && mapped <= d2.len_bytes(),
                    "non-monotonic map_pos at round {round}: {prev} -> {mapped}"
                );
                prev = mapped;
            }
        }

        // Map RangeSet and verify invariants (bounds + sorted order).
        ranges = ranges.map(&desc);
        if ranges.len() < 8 && d2.len_bytes() > 0 {
            let a = random_char_boundary(&d2, &mut rng);
            let b = random_char_boundary(&d2, &mut rng);
            let (from, to) = (a.min(b), a.max(b));
            let entry = if from == to {
                RangeEntry::point(from, 0, round as u32)
            } else {
                RangeEntry::new(from, to, round as u32)
            };
            ranges = ranges.update([entry], |_| true);
        }
        let mut prev_key = (0usize, i32::MIN, 0usize, i32::MIN);
        for e in ranges.iter() {
            assert!(e.from <= e.to && e.to <= d2.len_bytes());
            let key = (e.from, e.start_side, e.to, e.end_side);
            assert!(key >= prev_key, "RangeSet out of order at round {round}");
            prev_key = key;
        }

        // Keep doc size bounded so 500 rounds run in a few milliseconds.
        doc = if d2.len_bytes() > 512 {
            Text::from(d2.slice_str(0..d2.floor_char_boundary(256)).into_owned())
        } else {
            d2
        };
    }
}

#[test]
fn stress_grapheme_forward_backward_symmetry() {
    let samples = [
        "",
        "abc",
        "iiiiiiWWWWWW",
        "a😀中👨‍👩‍👧‍👦e\u{0301}\r\nb\nc",
        "🇺🇸🇯🇵🏳️‍🌈👩‍🔬e\u{0301}\u{0327}x",
    ];
    for s in samples {
        let doc = Text::from(s);
        let mut forward = vec![0usize];
        let mut cur = 0;
        while cur < doc.len_bytes() {
            let next = doc.next_grapheme(cur);
            assert!(next > cur && doc.is_char_boundary(next));
            forward.push(next);
            cur = next;
        }
        let mut backward = vec![doc.len_bytes()];
        let mut cur = doc.len_bytes();
        while cur > 0 {
            let prev = doc.prev_grapheme(cur);
            assert!(prev < cur && doc.is_char_boundary(prev));
            backward.push(prev);
            cur = prev;
        }
        backward.reverse();
        assert_eq!(forward, backward, "grapheme asymmetry on {s:?}");
    }
}
