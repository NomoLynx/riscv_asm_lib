use core_utils::debug::*;
use parser_lib::markdown_lang::*;
use std::path::PathBuf;
use std::sync::OnceLock;

fn md_table_to_string_row_table(file_name: &str) -> Result<StringValueTable, parser_lib::common::ParsingError> {
    let md_file = load_md_file(file_name)?;
    let tables = md_file.get_tables();
    let table =
        if tables.is_empty() {
            return Err(parser_lib::common::ParsingError::NoFound(
                (file!().to_string(), line!()).into(),
                format!("MD file has 0 table, The file is located at {file_name}"),
            ));
        } else {
            tables.first().unwrap()
        };

    let mut rows = Vec::default();
    for row in table.data_rows().to_owned().into_iter() {
        let mut output_row = Vec::default();
        for cell in row.iter() {
            output_row.push(cell.get_text().trim().to_string());
        }
        rows.push(output_row);
    }

    Ok(StringValueTable::new(rows))
}

pub type VersionEntry = (String, String, Option<String>); // (function name, library file name, version)

#[derive(Debug, Clone)]
pub struct ExternalFunctionVersions {
    values : Vec<VersionEntry>,
}

impl ExternalFunctionVersions {
    pub fn new() -> Self {
        Self { values: Vec::new() }
    }

    pub fn merge(&mut self, other: &Self) {
        for entry in &other.values {
            self.values.push(entry.clone());
        }
    }

    pub fn find_version(&self, function_name: &str) -> Option<(String, Vec<String>)> {
        let mut results = Vec::new();
        let mut lib_name = String::new();
        for (func, lib, ver) in &self.values {
            if func == function_name {
                if ver.is_some() {
                    results.push(ver.clone().unwrap());
                }

                if lib_name.is_empty() {
                    lib_name = lib.to_string();
                }
                else {
                    if lib_name != *lib {
                        // different library name found, return None
                        return None;
                    }
                }
            }
        }

        if lib_name.is_empty() {
            return None;
        }
        
        Some(( lib_name, results ))      
    }
}

/// implement iterator for ExternalFunctionVersions
impl IntoIterator for ExternalFunctionVersions {
    type Item = VersionEntry;
    type IntoIter = std::vec::IntoIter<VersionEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.values.into_iter()
    }
}

/// implement iterator for &ExternalFunctionVersions not consume it
/// so that we can iterate multiple times
impl<'a> IntoIterator for &'a ExternalFunctionVersions {
    type Item = VersionEntry;
    type IntoIter = std::vec::IntoIter<VersionEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.values.clone().into_iter()
    }
}

impl Default for ExternalFunctionVersions {
    fn default() -> Self {
        // Every default CodeGenConfiguration needs this table, so keep the first
        // successful load instead of reading and parsing the file again.
        static LOADED: OnceLock<ExternalFunctionVersions> = OnceLock::new();
        if let Some(versions) = LOADED.get() {
            return versions.clone();
        }
        let versions = Self::load_default();
        if !versions.values.is_empty() {
            let _ = LOADED.set(versions.clone());
        }
        versions
    }
}

impl ExternalFunctionVersions {
    fn load_default() -> Self {
        let manifest_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("r5asm")
            .join("r5asm_data")
            .join("external_linux_functions.md");

        let manifest_path = manifest_path.to_string_lossy().to_string();
        let string_value_table = md_table_to_string_row_table(&manifest_path)
            .or_else(|_| md_table_to_string_row_table("r5asm_data/external_linux_functions.md"))
            .unwrap_or_else(|err| {
                error_string(format!("warning: failed to load external function versions: {err:?}"));
                StringValueTable::new(Vec::new())
            });

        string_value_table.into()
    }
}

impl From<&PathBuf> for ExternalFunctionVersions {
    fn from(value: &PathBuf) -> Self {
        let manifest_path = value.to_string_lossy().to_string();
        let string_value_table = md_table_to_string_row_table(&manifest_path)
            .unwrap_or_else(|err| {
                error_string(format!("warning: failed to load external function versions: {err:?}"));
                StringValueTable::new(Vec::new())
            });

        string_value_table.into()
    }
}

impl From<PathBuf> for ExternalFunctionVersions {
    fn from(value: PathBuf) -> Self {
        (&value).into()
    }
}

impl From<&StringValueTable> for ExternalFunctionVersions {
    fn from(table: &StringValueTable) -> Self {
        let mut values: Vec<VersionEntry> = Vec::new();
        for row in table.get_table() {
            if row.len() >= 3 {
                let function_name = row[0].clone();
                let library_name = row[1].clone();
                let version = if row[2].trim().is_empty() { None } 
                                              else { Some(row[2].trim().to_string()) };
                values.push((function_name, library_name, version));
            }
        }
        ExternalFunctionVersions { values }
    }
}

impl From<StringValueTable> for ExternalFunctionVersions {
    fn from(table: StringValueTable) -> Self {
        ExternalFunctionVersions::from(&table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_works_outside_r5asm_cwd() {
        let original = std::env::current_dir().expect("current_dir should be available");
        let temp = std::env::temp_dir();
        std::env::set_current_dir(&temp).expect("should be able to switch cwd");

        let result = std::panic::catch_unwind(ExternalFunctionVersions::default);

        std::env::set_current_dir(original).expect("should restore cwd");

        assert!(result.is_ok(), "default external function version lookup should not depend on cwd");
        let versions = result.unwrap();
        assert!(versions.find_version("printf").is_some() || versions.into_iter().next().is_some());
    }
}