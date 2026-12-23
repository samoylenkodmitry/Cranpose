use std::collections::BTreeMap;

use crate::directives::Directive;

// The longest condition written out in every directive that takes it.
const MAX_INLINE: usize = 60;

// The long conditions that a module's directives take more than once, each
// with the macro that stands for it. The macro's name comes from the text, so
// the templates of one module name a condition alike and share the code
// around it.
pub(crate) struct Definitions {
    names: BTreeMap<String, String>,
}

impl Definitions {
    pub(crate) fn of(directives: &[(Directive, usize)]) -> Self {
        let mut uses: BTreeMap<String, usize> = BTreeMap::new();
        for (directive, count) in directives {
            if let Some(condition) = directive.condition() {
                *uses.entry(condition.text()).or_default() += count;
            }
        }
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        for (text, uses) in uses {
            if uses < 2 || text.len() <= MAX_INLINE {
                continue;
            }
            let mut hash = text.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
                (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
            });
            while names.values().any(|name| *name == macro_name(hash)) {
                hash = hash.wrapping_add(1);
            }
            names.insert(text, macro_name(hash));
        }
        Self { names }
    }

    // The macro that stands for the condition `text`, where one does.
    pub(crate) fn name(&self, text: &str) -> Option<&str> {
        self.names.get(text).map(String::as_str)
    }

    // Text and name of each condition whose name is one of `used`.
    pub(crate) fn reached<'s>(
        &'s self,
        used: &'s [String],
    ) -> impl Iterator<Item = (&'s String, &'s String)> {
        self.names.iter().filter(|(_, name)| used.contains(name))
    }
}

fn macro_name(hash: u32) -> String {
    format!("CPD{hash:08x}")
}
