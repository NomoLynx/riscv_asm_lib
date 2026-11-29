use parser_lib::mermaid_flow::*;
use rust_macro::Accessors;

use crate::r5asm::asm_error::AsmError;

pub struct DataToAsmConfig {
    addressing_type: String,
}

impl DataToAsmConfig {
    pub fn new(addressing_type: impl Into<String>) -> Self {
        Self {
            addressing_type: addressing_type.into(),
        }
    }
}

impl Default for DataToAsmConfig {
    fn default() -> Self {
        DataToAsmConfig::new(".word")
    }
}

impl From<&crate::r5asm::code_gen_config::CodeGenConfiguration> for DataToAsmConfig {
    fn from(config: &crate::r5asm::code_gen_config::CodeGenConfiguration) -> Self {
        if config.get_xlen() == 64 {
            DataToAsmConfig::new(".dword")
        } else {
            DataToAsmConfig::new(".word")
        }
    }
}

impl From<&mut crate::r5asm::code_gen_config::CodeGenConfiguration> for DataToAsmConfig {
    fn from(config: &mut crate::r5asm::code_gen_config::CodeGenConfiguration) -> Self {
        Self::from(&*config)
    }
}

#[derive(Accessors)]
pub struct NodeType {
    name: String,
    value: Option<String>, 
    links: Vec<Link>
}

impl NodeType {
    /// Adds a link to the node if it does not already exist.
    pub fn add_link(&mut self, link_name: String, to: String) {
        if !self.links.iter().any(|x| x.name == link_name) {
            self.links.push((link_name, to).into());
        }
    }

    fn to_value_label(&self) -> String {
        format!("{}_value", self.name)
    }

    fn to_code(&self, config: &DataToAsmConfig) -> String {
        let name = &self.name;
        let mut result = format!("{name}:\r\n");

        let mut statements = Vec::new();

        // add value ptr statement
        result.push_str(& format!("{name}_value_ptr: {} {}\r\n", 
            config.addressing_type, self.to_value_label()));

        // add link statements to the node's code
        for link in &self.links {
            statements.push(link.to_code(&self.name, config));
        }

        result = format!("{result}{}", statements.join("\r\n"));
        result
    }
}

impl Default for NodeType {
    fn default() -> Self {
        NodeType {
            name: String::new(),
            value: None,
            links: Vec::new()
        }
    }
}

pub struct Link {
    name: String,
    to : String,
}

impl Link {
    pub fn to_code(&self, from:&str, config: &DataToAsmConfig) -> String {
        let to_tag = if self.name_valid() { format!("{}", self.name) } 
                            else { format!("{}", self.to) };
        let asm_label = format!("{from}_{to_tag}");
        let statement = format!("{asm_label}: {} {}", 
            config.addressing_type,
            self.to);
        statement
    }

    pub fn name_valid(&self) -> bool {
        !self.name.is_empty()
    }
}

impl Default for Link {
    fn default() -> Self {
        Link {
            name: String::new(),
            to: String::new()
        }
    }
}

impl From<(String, String)> for Link {
    fn from(n: (String, String)) -> Self {
        let (name, to) = n;
        Link { name, to }
    }
}

pub struct FlowchartAsm {
    nodes: Vec<NodeType>
}

impl FlowchartAsm {
    pub fn from_flowchart(flowchart:&FlowChartProgram) -> Result<Self, AsmError> {
        let mut result = FlowchartAsm::default();
        for stmt in flowchart.get_stmts() {
            if let Some(link) = stmt.get_flow_chart_mulitple_links() {
                if link.len() == 1 {
                    let first_item = link.get_flowchart_mutiple_links()
                                        .get_flowchart_pair_nodes()
                                        .iter()
                                        .nth(0)
                                        .unwrap();
                    let (from, link_type, to) = first_item;
                    result.add_left_node(from, link_type.as_ref(), to.as_ref());
                    result.add_right_node(to.as_ref());
                }
                else {
                    return Err(AsmError::GeneralError((file!(), line!()).into(), 
                        format!("Flow chart multiple links length is not 1 for statement")))
                }
            }
            else {
                return Err(AsmError::GeneralError((file!(), line!()).into(), 
                    format!("Failed to get flow chart multiple links for statement")))
            }
        }

        Ok(result)
    }

    fn add_left_node(&mut self, from: &FlowChartNode, link_type: Option<&FlowchartLinkType>, to: Option<&FlowChartNode>) {
        let node_name = from.get_node_name(); 
        let node_value = from.get_node_text();

        let link_name = link_type.map_or(String::new(), |lt| lt.get_label());

        let n = self.find_or_create(&node_name);
        if !node_value.is_empty() {
            n.value = Some(node_value);
        }

        if let Some(to_name) = to {
            let to_name = to_name.get_node_name();
            n.add_link(link_name, to_name);
        }
    }

    fn add_right_node(&mut self, to: Option<&FlowChartNode>) {
        if let Some(to) = to {
            let node_name = to.get_node_name();
            let node_value = to.get_node_text();

            let n = self.find_or_create(&node_name);
            if !node_value.is_empty() {
                n.value = Some(node_value);
            }
        }
        else {
            
        }
    }

    fn find_or_create(&mut self, node_name: &str) -> &mut NodeType {
        if let Some(index) = self.nodes.iter().position(|node| node.name == node_name) {
            return &mut self.nodes[index];
        }

        self.nodes.push(NodeType {
            name: node_name.to_string(),
            ..Default::default()
        });
        self.nodes.last_mut().unwrap()
    }

    pub fn to_asm_data_section_code(&self, config: &DataToAsmConfig) -> Result<String, AsmError> {
        let mut code = String::new();

        let mut statements = Vec::new();
        for node in &self.nodes {
            let node_code = node.to_code(config);
            if !node_code.is_empty() {
                statements.push(format!("{node_code}"));
            }
        }

        if !statements.is_empty() {
            code.push_str(".data\r\n\r\n");
            code.push_str(&statements.join("\r\n"));
        }

        // add value labels for each node
        let mut data_entries = Vec::new();
        for node in &self.nodes {
            if let Some(v) = node.get_value() {
                data_entries.push(format!("{}: {} {v}", 
                    node.to_value_label(), ".word"));
            }
        }

        if !data_entries.is_empty() {
            code.push_str("\r\n\r\n");
            code.push_str(&data_entries.join("\r\n"));
        }

        Ok(code)
    }

}

impl From<&FlowChartProgram> for FlowchartAsm {
    fn from(program: &FlowChartProgram) -> Self {
        Self::from_flowchart(program)
            .unwrap()
    }
}

impl Default for FlowchartAsm {
    fn default() -> Self {
        FlowchartAsm {
            nodes: Vec::new()
        }
    }
}