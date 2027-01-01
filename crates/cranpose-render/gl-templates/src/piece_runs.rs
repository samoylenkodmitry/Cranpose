//! The pieces of GLSL that templates share. Pieces that stand together
//! wherever one of them stands are one piece.

use std::collections::BTreeMap;

// What stands beside a piece in the templates that hold it.
#[derive(Clone, Copy, PartialEq)]
enum Beside {
    Nothing,
    One(usize),
    Several,
}

fn see(beside: &mut Option<Beside>, piece: Option<usize>) {
    let piece = piece.map_or(Beside::Nothing, Beside::One);
    *beside = Some(match *beside {
        Some(seen) if seen != piece => Beside::Several,
        _ => piece,
    });
}

// The pieces of the templates of a source file, each text once.
#[derive(Default)]
pub(crate) struct PieceRuns {
    // Each piece, numbered in the order of the first places.
    pieces: BTreeMap<String, usize>,
    // The pieces of each template.
    templates: Vec<Vec<usize>>,
}

impl PieceRuns {
    pub(crate) fn push_template(&mut self, pieces: impl Iterator<Item = String>) {
        let template = pieces.map(|piece| {
            let next = self.pieces.len();
            *self.pieces.entry(piece).or_insert(next)
        });
        self.templates.push(template.collect());
    }

    // The text of each piece after its runs are joined, by the piece that
    // starts the run, and those pieces of each template.
    pub(crate) fn joined(self) -> (BTreeMap<usize, String>, Vec<Vec<usize>>) {
        let mut texts = vec![String::new(); self.pieces.len()];
        for (text, piece) in self.pieces {
            texts[piece] = text;
        }
        let mut before = vec![None; texts.len()];
        let mut after = before.clone();
        for template in &self.templates {
            // The first piece, the `#version` line, stays one of its own.
            let (version, code) = template.split_at(template.len().min(1));
            for stretch in [version, code] {
                let mut last = None;
                for (at, &piece) in stretch.iter().enumerate() {
                    see(&mut before[piece], last.replace(piece));
                    see(&mut after[piece], stretch.get(at + 1).copied());
                }
            }
        }
        let goes_on = |piece: usize| matches!(before[piece], Some(Beside::One(last)) if after[last] == Some(Beside::One(piece)));
        let mut joined = BTreeMap::new();
        for start in (0..texts.len()).filter(|&piece| !goes_on(piece)) {
            let mut text = std::mem::take(&mut texts[start]);
            let mut last = start;
            while let Some(Beside::One(next)) = after[last]
                && goes_on(next)
            {
                text.push_str(&texts[next]);
                last = next;
            }
            joined.insert(start, text);
        }
        let mut templates = self.templates;
        for template in &mut templates {
            template.retain(|piece| joined.contains_key(piece));
        }
        (joined, templates)
    }
}
