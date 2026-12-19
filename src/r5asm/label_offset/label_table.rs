use std::collections::{BTreeMap, HashMap};

use super::super::r5asm_pest::SectionItem2;
use super::LabelOffsetTableEntry;
use super::Label;

#[derive(Debug, Clone)]
pub struct LabelTable<'a> {
    entries: BTreeMap<LabelOffsetTableEntry, &'a SectionItem2>,
    by_real_name: HashMap<String, Vec<&'a SectionItem2>>,
}

impl<'a> LabelTable<'a> {
    /// add item
    pub (crate) fn add(&mut self, entry: LabelOffsetTableEntry, item: &'a SectionItem2) {
        let real_name = entry.get_label().get_real_name().to_string();
        if self.entries.insert(entry, item).is_none() {
            self.by_real_name.entry(real_name).or_default().push(item);
        }
    }

    /// check if _start or main label exists, which is the entry point of the program
    pub (crate) fn get_entry_address(&self) -> Option<usize> {
        let start = "_start";
        if let Some(n) = self.get(start) {
            Some(n.get_offset())            
        }
        else {
            let main_tag = "main";
            if let Some(m) = self.get(main_tag) {
                Some(m.get_offset())
            }
            else {
                None
            }
        }
    }

    /// find the SectionItem2 by the label name, if there are multiple match, then panic
    pub (crate) fn get(&self, str_key:&str) -> Option<&'a SectionItem2> {
        self.get_checked(str_key).unwrap_or_else(|error| panic!("{error}"))
    }

    pub(crate) fn get_checked(&self, str_key: &str) -> Result<Option<&'a SectionItem2>, crate::r5asm::asm_error::AsmError> {
        let label = Label::from(str_key);
        let item = match self.by_real_name.get(label.get_real_name()) {
            Some(found_items) if found_items.len() == 1 => Some(found_items[0]),
            None => None,
            Some(found_items) if found_items.is_empty() => None,
            Some(items) => {
                let message = format!("Multiple entries found for label '{str_key}'");
                crate::r5asm::diagnostics::note_failure("ASM_AMBIGUOUS_SYMBOL", &message, items[1].get_source().cloned(), None);
                return Err(crate::r5asm::asm_error::AsmError::GeneralError((file!(), line!()).into(), message));
            }
        };
        Ok(item)
    }

    /// get keys of the label table
    pub (crate) fn keys(&self) -> Vec<&Label> {
        self.entries.keys()
            .map(|entry| entry.get_label())
            .collect()
    }

    /// get the entries of the label table
    pub (crate) fn entries(&self) -> Vec<&LabelOffsetTableEntry> {
        self.entries.keys().collect()
    }
}

impl<'a> FromIterator<(&'a LabelOffsetTableEntry, &'a SectionItem2)> for LabelTable<'a> {
    fn from_iter<I: IntoIterator<Item = (&'a LabelOffsetTableEntry, &'a SectionItem2)>>(iter: I) -> Self {
        let mut table = LabelTable::default();
        for (key, value) in iter {
            table.add(key.clone(), value);
        }
        table
    }
}

impl<'a> IntoIterator for LabelTable<'a> {
    type Item = (LabelOffsetTableEntry, &'a SectionItem2);
    type IntoIter = std::collections::btree_map::IntoIter<LabelOffsetTableEntry, &'a SectionItem2>;
    
    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl Default for LabelTable<'_> {
    fn default() -> Self {
        LabelTable {
            entries: BTreeMap::new(),
            by_real_name: HashMap::new(),
        }
    }
}