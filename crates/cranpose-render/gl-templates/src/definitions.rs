use std::collections::BTreeMap;

/// The longest preprocessor expression written out where it is used; a
/// longer one is a macro of its own ([`Definitions`]).
const MAX_INLINE: usize = 24;

/// Long preprocessor expressions, each a macro named by a hash of its text:
/// directives that combine them stay short, and the templates of one module
/// name an expression alike, so they share the code around it.
#[derive(Default)]
pub(crate) struct Definitions {
    names: BTreeMap<String, String>,
    /// Name and text, in the order made: a text names only earlier ones.
    texts: Vec<(String, String)>,
}

impl Definitions {
    /// `text`, or the macro that stands for it where it is long.
    pub(crate) fn name(&mut self, text: String) -> String {
        if text.len() <= MAX_INLINE {
            return text;
        }
        if let Some(name) = self.names.get(&text) {
            return name.clone();
        }
        let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
        let name = format!("CPD{:012x}", hash >> 16);
        self.names.insert(text.clone(), name.clone());
        self.texts.push((name.clone(), text));
        name
    }

    /// The definitions `directives` name, with those they name in turn.
    pub(crate) fn reached<'s>(&'s self, directives: &[String]) -> Vec<&'s (String, String)> {
        let mut wanted: Vec<&str> = Vec::new();
        let mut pending: Vec<&str> = directives.iter().map(String::as_str).collect();
        while let Some(text) = pending.pop() {
            for (at, _) in text.match_indices("CPD") {
                let name = &text[at..text.len().min(at + 15)];
                if !wanted.contains(&name)
                    && let Some((_, inner)) = self.texts.iter().find(|(known, _)| known == name)
                {
                    wanted.push(name);
                    pending.push(inner);
                }
            }
        }
        self.texts
            .iter()
            .filter(|(name, _)| wanted.contains(&name.as_str()))
            .collect()
    }
}
