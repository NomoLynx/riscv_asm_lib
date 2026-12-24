use parser_lib::mermaid_sequence::*;
use rust_macro::Accessors;


#[derive(Debug, Clone, Accessors)]
pub struct SequenceData {
    timeline_seq : u32,
    from : String,
    to: String,
}

impl From<&MessageStatement> for SequenceData {
    fn from(msg: &MessageStatement) -> Self {
        SequenceData {
            timeline_seq: 0,
            from: msg.get_message_actor_from().clone(),
            to: msg.get_message_actor_to().clone(),
        }
    }
}

fn get_seqdata_from_diagram(diagram: &SequenceProgram) -> Vec<SequenceData> {
    let mut seqdata_list = vec![];

    for msg in diagram.get_message_statement() {
        seqdata_list.push(msg.into());
    }

    seqdata_list
}

pub fn get_code_from_seqdata(seqdata : &Vec<SequenceData>, diagram: &SequenceProgram) -> String {
    let mut code = vec![];

    // let all_participants = diagram.get_participants();

    for seq in seqdata {
        let from_code_fn_name = format!("{}_{}", seq.get_from(), seq.get_timeline_seq());  
        let msg_code_fn_name = format!("{}_{}_{}", seq.get_from(), seq.get_to(), seq.get_timeline_seq());
        
        let from_code = format!("{from_code_fn_name}:\ncall{msg_code_fn_name}\nret");
        let to_code = format!("{}_{}:\nret", seq.get_to(), seq.get_timeline_seq());
        let msg_code = format!("{msg_code_fn_name}:\nret");

        code.push(from_code);
    }

    code.join("\n\n")
}