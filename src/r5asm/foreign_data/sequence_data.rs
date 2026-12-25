use parser_lib::mermaid_sequence::*;
use rust_macro::Accessors;
use core_utils::filesystem::*;
use core_utils::datetime::DateTime;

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

pub fn get_seqdata_from_diagram(diagram: &SequenceProgram, file_name: &str) -> String {
    let mut seqdata_list = vec![];

    let mut timeline_seq = 0;
    for msg in diagram.get_message_statement() {
        let mut data_item: SequenceData = msg.into();
        data_item.set_timeline_seq(timeline_seq);
        timeline_seq += 1;
        seqdata_list.push(data_item);
    }

    let code = get_code_from_seqdata(&seqdata_list, diagram);
    let name = get_file_name_without_extension(file_name)
                                .unwrap_or(format!("file_name_{}", DateTime::now().ticks()));
    let r = format!("# Sequence code from file \n.text\n{name}:\n{code}\nret");
    r
}

pub fn get_code_from_seqdata(seqdata : &Vec<SequenceData>, diagram: &SequenceProgram) -> String {
    let mut code = vec![];

    code.push(format!("push64 ra"));

    let all_participants = diagram.get_all_participants();

    for seq in seqdata {
        let time_seq = seq.get_timeline_seq(); 
        let get_name = |actor: &String| all_participants.get(actor).unwrap_or(actor).to_string(); 
        let msg_code_fn_name = format!("{}_{}_{}", get_name(seq.get_from()), get_name(seq.get_to()), time_seq);
        
        let msg_code = format!("call {msg_code_fn_name}");

        code.push(msg_code);
    }

    code.push(format!("pop64 ra"));
    code.join("\n\n")
}