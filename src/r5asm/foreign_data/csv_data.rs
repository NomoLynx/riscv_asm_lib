use core_utils::number::*;
use parser_lib::csv::CSVFile;
use rust_macro::{Accessors, GetMut};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CVSDataType {
    Int16,
    Int32,
    Float32,
    Float64
}

impl CVSDataType {
    pub fn to_asm_type(&self) -> &str {
        match self {
            CVSDataType::Int16 => ".half",
            CVSDataType::Int32 => ".word",
            CVSDataType::Float32 => ".float",
            CVSDataType::Float64 => ".double",
        }
    }
}

#[derive(Accessors, GetMut)]
pub struct CSVData {
    name: String,
    data_type : CVSDataType,
    data : Vec<Vec<String>>,
}

impl CSVData {
    /// Converts the CSV data into assembly code.
    /// Returns an error if the CSV data is invalid.
    pub fn to_asm(&self) -> Result<String, String> {
        if !self.is_valid_data() {
            return Err("Invalid CSV data".to_string());
        }

        let mut asm_code = format!(".data\n{}:\n", self.get_name());
        for (row_index, row) in self.get_data().iter().enumerate() {
            let row_var_name = format!("{}_{row_index}", self.get_name());
            asm_code.push_str(&format!("{row_var_name}: {}", self.get_data_type().to_asm_type()));
            asm_code.push_str(&row.join(", "));
            asm_code.push_str("\n");
        }

        Ok(asm_code)
    }

    /// check if the CSV data is valid based on its type
    /// Returns true if all data entries can be parsed into the specified type, 
    /// false otherwise
    pub fn is_valid_data(&self) -> bool {
        for row in self.get_data() {
            for entry in row {
                let valid = match self.get_data_type() {
                    CVSDataType::Int16 => get_i16_from_str(entry).is_ok(),
                    CVSDataType::Int32 => get_i32_from_str(entry).is_ok(),
                    CVSDataType::Float32 => get_f32_from_str(entry).is_ok(),
                    CVSDataType::Float64 => get_f64_from_str(entry).is_ok(),
                };
                if !valid {
                    return false;
                }
            }
        }
        true
    }

}

impl From<(String, CSVFile)> for CSVData {
    fn from(tuple: (String, CSVFile)) -> Self {
        let (name, csv_file) = tuple;
        Self {
            name,
            data_type: CVSDataType::Int32, // Default type, adjust as needed
            data: csv_file.into(),
        }
    }
}