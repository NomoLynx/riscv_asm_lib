use std::collections::HashMap;
use std::fmt::Debug;

use super::*;

/// label offset table is a table which contains label and it's offset
/// it is used to resolve labels in the code, so that we can get the offset of the label
/// it also contains the sequence number of the label, which is used to resolve forward and backward labels
/// forward labels are labels which are defined after the current instruction
/// backward labels are labels which are defined before the current instruction
/// normal labels are labels which are defined in the same section as the current instruction
#[derive(Clone)]
pub struct LabelOffsetTable {
    entries: Vec<LabelOffsetTableEntry>,
    by_real_name: HashMap<String, Vec<usize>>,
}

impl LabelOffsetTable {
    pub fn new() -> Self {
        LabelOffsetTable {
            entries: Vec::new(),
            by_real_name: HashMap::new(),
        }
    }

    pub fn add_entry(&mut self, label: String, offset: usize, sequence_number: usize, related_label: &str) {
        let entry = LabelOffsetTableEntry::new(label.into(), offset, sequence_number, related_label);
        let idx = self.entries.len();
        let real_name = entry.label.get_real_name().to_string();
        self.entries.push(entry);
        self.by_real_name.entry(real_name).or_default().push(idx);
    }

    pub fn get_offset(&self, label: &str, offset : usize, related_label: Option<&String>) -> Option<usize> {
        let target_label = LabelIndicator::from(label);
        if target_label.is_pcrel_lo() { //it is %pcrel_lo 
            let (back, _) = self.get_back_forward_label_offset("%pcrel_hi", offset, related_label);
            back
        } 
        else if target_label.is_normal() {
            self.by_real_name
                .get(target_label.get_real_name())
                .and_then(|idxs| idxs.first())
                .map(|&idx| self.entries[idx].offset)
        }
        else {
            let (back, foward) = self.get_back_forward_label_offset(label, offset, related_label);
            let r = if target_label.is_backward() {
                back
            } else if target_label.is_forward() {
                foward
            } else {
                None // Should not happen, as we check for normal labels above
            };

            // if the label is not found, 
            // try to find the label with the same name
            if r.is_none() {
                self.by_real_name
                    .get(target_label.get_real_name())
                    .and_then(|idxs| idxs.first())
                    .map(|&idx| self.entries[idx].offset)
            }
            else {
                r
            }
        }
    }

    pub fn entries(&self) -> &Vec<LabelOffsetTableEntry> {
        &self.entries
    }

    pub fn contains_key(&self, label: &str) -> bool {
        let target = LabelIndicator::from(label);
        self.by_real_name
            .get(target.get_real_name())
            .is_some_and(|v| !v.is_empty())
    }

    pub fn get_back_forward_label_offset(&self, label: &str, offset : usize, related_label: Option<&String>) -> (Option<usize>, Option<usize>) {
        let mut back_offset = None;
        let mut forward_offset = None;

        let target = LabelIndicator::from(label);
        let Some(idxs) = self.by_real_name.get(target.get_real_name()) else {
            return (None, None);
        };
        let related_target = related_label.map(|s| LabelIndicator::from(s.as_str()));

        // get a list of entries with the label and sorted by sequence number
        let mut entries: Vec<&LabelOffsetTableEntry> = idxs
            .iter()
            .map(|&idx| &self.entries[idx])
            .filter(|entry| {
                related_target
                    .as_ref()
                    .is_none_or(|rel| &entry.label == rel)
            })
            .collect();

        entries.sort_by_key(|entry| entry.sequence_number);

        // find the entry with it's sequence number just smaller than the given offset and the one with just larger than the given offset
        for entry in entries {
            if entry.offset < offset {
                back_offset = Some(entry.offset);
            } else if entry.offset > offset && forward_offset.is_none() {
                forward_offset = Some(entry.offset);
            }
        }

        (back_offset, forward_offset)
    }

    /// return the offset of a label, if the label is not found, return None
    /// the label must be the only label in the table, otherwise it will panic
    pub fn get_single_label_offset(&self, label: &str, offset_option : Option<usize>) -> Option<usize> {
        self.get_single_label_offset_checked(label, offset_option)
            .unwrap_or_else(|err| panic!("{err:?}"))
    }

    /// Checked variant of [`Self::get_single_label_offset`] that returns an [`AsmError`]
    /// instead of panicking when multiple normal definitions of `label` exist.
    pub fn get_single_label_offset_checked(
        &self,
        label: &str,
        offset_option: Option<usize>,
    ) -> Result<Option<usize>, crate::r5asm::asm_error::AsmError> {
        let target_label = LabelIndicator::from(label);
        if target_label.is_normal() {
            match self.by_real_name.get(target_label.get_real_name()) {
                Some(idxs) if idxs.len() == 1 => Ok(Some(self.entries[idxs[0]].offset)),
                None => Ok(None),
                Some(idxs) if idxs.is_empty() => Ok(None),
                Some(_) => Err(crate::r5asm::asm_error::AsmError::GeneralError(
                    (file!(), line!()).into(),
                    format!("Multiple entries found for label '{label}'"),
                )),
            }
        } else if let Some(offset) = offset_option {
            let (back, forward) = self.get_back_forward_label_offset(label, offset, None);
            if target_label.is_backward() {
                Ok(back)
            } else if target_label.is_forward() {
                Ok(forward)
            } else {
                Ok(None)
            }
        } else {
            Ok(None)
        }
    }

    /// set a label to global
    pub fn set_label_global(&mut self, label: &str) {
        let target = LabelIndicator::from(label);
        if let Some(idxs) = self.by_real_name.get(target.get_real_name()) {
            for &idx in idxs {
                self.entries[idx].set_global();
            }
        }
    }

    /// set the size of a label (e.g. function size)
    pub fn set_label_size(&mut self, label: &str, size:usize) {
        let target = LabelIndicator::from(label);
        if let Some(idxs) = self.by_real_name.get(target.get_real_name()) {
            for &idx in idxs {
                self.entries[idx].meta_data.set_size(size.into());
            }
        }
    }

    /// set the metadata kind for a label, e.g. @function or @object
    pub fn set_label_type(&mut self, label: &str, metadata_type: SectionMetaDataType) {
        let target = LabelIndicator::from(label);
        if let Some(idxs) = self.by_real_name.get(target.get_real_name()) {
            for &idx in idxs {
                self.entries[idx].meta_data.set_label_type(metadata_type.clone());
            }
        }
    }

    /// get all global labels
    pub fn get_global_labels(&self) -> Vec<&LabelOffsetTableEntry> {
        self.entries.iter()
            .filter(|entry| entry.meta_data.is_global())
            .collect()
    }

    /// get all global function labels
    pub fn get_global_function_labels(&self) -> Vec<&LabelOffsetTableEntry> {
        self.entries.iter()
            .filter(|entry| entry.meta_data.is_global() && entry.meta_data.is_function())
            .collect()
    }
}

impl FromIterator<(String, usize)> for LabelOffsetTable {
    fn from_iter<T: IntoIterator<Item = (String, usize)>>(iter: T) -> Self {
        let mut table = LabelOffsetTable::new();

        let mut seq = 0; // Default sequence number, can be modified if needed
        for (label, offset) in iter {
            table.add_entry(label, offset, seq, ""); // sequence_number is set to 0 by default
            seq += 1; // Increment sequence number for each entry
        }

        table
    }
}

impl Debug for LabelOffsetTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LabelOffsetTable with {} entries:", self.entries.len())?;
        for entry in &self.entries {
            write!(f, "\n  {:?}", entry)?;
        }
        write!(f, "\nEnd of LabelOffsetTable\n")?;

        Ok(())
    }
}

impl From<LabelTable<'_>> for LabelOffsetTable {
    fn from(label_table: LabelTable) -> Self {
        let mut table = LabelOffsetTable::new();
        for (entry, _) in label_table {
            table.add_entry(entry.label.into(), entry.offset, entry.sequence_number, entry.related_lable.name());
        }
        table
    }
}

impl Default for LabelOffsetTable {
    fn default() -> Self {
        LabelOffsetTable::new()
    }
}

pub type Label = LabelIndicator;

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct LabelOffsetTableEntry { 
    label : Label,
    offset : usize,
    sequence_number : usize,
    related_lable: LabelIndicator,
    meta_data : SectionMetaData,
}

impl LabelOffsetTableEntry {
    pub fn new(label: Label, offset: usize, sequence_number: usize, related_label:&str) -> Self {
        Self { label, offset, sequence_number, related_lable: related_label.into(), meta_data: SectionMetaData::default() }
    }

    pub fn with_related_label(label: Label, offset: usize, sequence_number: usize, related_label: LabelIndicator) -> Self {
        Self { label, offset, sequence_number, related_lable: related_label, meta_data: SectionMetaData::default() }
    }

    pub fn get_label(&self) -> &Label {
        &self.label
    }

    pub fn get_offset(&self) -> usize {
        self.offset
    }

    pub fn get_symbol_size(&self) -> usize {
        self.meta_data.get_size().copied()
            .unwrap_or(0)
    }

    pub fn is_function(&self) -> bool {
        self.meta_data.is_function()
    }

    pub fn is_global(&self) -> bool {
        self.meta_data.is_global()
    }

    pub fn get_sequence_number(&self) -> usize {
        self.sequence_number
    }

    pub fn get_related_label(&self) -> &LabelIndicator {
        &self.related_lable
    }

    pub fn set_global(&mut self) {
        self.meta_data.set_global();
    }
}

impl Debug for LabelOffsetTableEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LabelOffsetTableEntry {{ label: {} @ 0x{offset:X} or {offset} , sequence: {seq} }}", 
            self.label.name(), offset=self.offset, seq=self.sequence_number)
    }
}

impl Ord for LabelOffsetTableEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.sequence_number.cmp(&other.sequence_number)
    }
}

impl PartialOrd for LabelOffsetTableEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}