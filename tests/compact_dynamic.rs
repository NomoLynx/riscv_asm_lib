use std::{env, fs, path::Path, time::{SystemTime, UNIX_EPOCH}};
use riscv_asm_lib::r5asm::{
    assembler::build_asm, code_gen_config::CodeGenConfiguration,
    dynamic_structure::ELFPLTSection, OPTIMIZE_TO_COMPACT_CODE,
};

// This integration-test process isolates the existing process-global opt-in.
#[test]
fn compact_dynamic_elf_preserves_fixed_plt_layout() {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("compact-plt-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let old_cwd = env::current_dir().unwrap();
    env::set_current_dir(&folder).unwrap();
    let input = folder.join("input.s");
    let output = folder.join("output.elf");
    fs::write(&input, ".data\n.extern printf\n.text\n_start:\naddi x8, x8, 1\naddi a0, x0, 42\naddi a7, x0, 93\necall\n").unwrap();
    unsafe { OPTIMIZE_TO_COMPACT_CODE = true; }
    let result = build_asm(input.to_str().unwrap(), output.to_str().unwrap(), &mut CodeGenConfiguration::default());
    unsafe { OPTIMIZE_TO_COMPACT_CODE = false; }
    env::set_current_dir(old_cwd).unwrap();
    result.expect("dynamic ELF must retain its precomputed PLT layout");
    let bytes = fs::read(&output).unwrap();
    let flags = u32::from_le_bytes(bytes[48..52].try_into().unwrap());
    assert_ne!(flags & 1, 0);

    unsafe { OPTIMIZE_TO_COMPACT_CODE = true; }
    let mut plt = ELFPLTSection::default();
    plt.set_virtual_address(0x1000);
    plt.set_got_plt_virtual_address(0x5000);
    plt.add_symbol();
    let code = plt.generate_code();
    unsafe { OPTIMIZE_TO_COMPACT_CODE = false; }
    assert_eq!(code.len(), plt.get_size());
    assert_eq!(code.len(), 48);
    assert!(code.chunks_exact(4).all(|word| u32::from_le_bytes(word.try_into().unwrap()) & 3 == 3));
    fs::remove_file(input).unwrap();
    fs::remove_file(output).unwrap();
}
