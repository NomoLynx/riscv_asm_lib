use std::collections::HashMap;

use core_utils::debug::*;
use super::asm_error::AsmError;

#[derive(Debug, Clone)]
pub struct Register {
    from_abi: HashMap<&'static str, i32>,
}

impl Register {
    pub fn new() -> Self {
        let mut from_abi = HashMap::new();
        from_abi.insert("ZERO", 0);
        from_abi.insert("RA", 1);
        from_abi.insert("SP", 2);
        from_abi.insert("GP", 3);
        from_abi.insert("TP", 4);
        from_abi.insert("T0", 5);
        from_abi.insert("T1", 6);
        from_abi.insert("T2", 7);
        from_abi.insert("S0", 8);
        from_abi.insert("FP", 8);
        from_abi.insert("S1", 9);
        from_abi.insert("A0", 10);
        from_abi.insert("A1", 11);
        from_abi.insert("A2", 12);
        from_abi.insert("A3", 13);
        from_abi.insert("A4", 14);
        from_abi.insert("A5", 15);
        from_abi.insert("A6", 16);
        from_abi.insert("A7", 17);
        from_abi.insert("S2", 18);
        from_abi.insert("S3", 19);
        from_abi.insert("S4", 20);
        from_abi.insert("S5", 21);
        from_abi.insert("S6", 22);
        from_abi.insert("S7", 23);
        from_abi.insert("S8", 24);
        from_abi.insert("S9", 25);
        from_abi.insert("S10", 26);
        from_abi.insert("S11", 27);
        from_abi.insert("T3", 28);
        from_abi.insert("T4", 29);
        from_abi.insert("T5", 30);
        from_abi.insert("T6", 31);
        from_abi.insert("X0", 0);
        from_abi.insert("X1", 1);
        from_abi.insert("X2", 2);
        from_abi.insert("X3", 3);
        from_abi.insert("X4", 4);
        from_abi.insert("X5", 5);
        from_abi.insert("X6", 6);
        from_abi.insert("X7", 7);
        from_abi.insert("X8", 8);
        from_abi.insert("X9", 9);
        from_abi.insert("X10", 10);
        from_abi.insert("X11", 11);
        from_abi.insert("X12", 12);
        from_abi.insert("X13", 13);
        from_abi.insert("X14", 14);
        from_abi.insert("X15", 15);
        from_abi.insert("X16", 16);
        from_abi.insert("X17", 17);
        from_abi.insert("X18", 18);
        from_abi.insert("X19", 19);
        from_abi.insert("X20", 20);
        from_abi.insert("X21", 21);
        from_abi.insert("X22", 22);
        from_abi.insert("X23", 23);
        from_abi.insert("X24", 24);
        from_abi.insert("X25", 25);
        from_abi.insert("X26", 26);
        from_abi.insert("X27", 27);
        from_abi.insert("X28", 28);
        from_abi.insert("X29", 29);
        from_abi.insert("X30", 30);
        from_abi.insert("X31", 31);

        from_abi.insert("V0", 0);
        from_abi.insert("V1", 1);
        from_abi.insert("V2", 2);
        from_abi.insert("V3", 3);
        from_abi.insert("V4", 4);
        from_abi.insert("V5", 5);
        from_abi.insert("V6", 6);
        from_abi.insert("V7", 7);
        from_abi.insert("V8", 8);
        from_abi.insert("V9", 9);
        from_abi.insert("V10", 10);
        from_abi.insert("V11", 11);
        from_abi.insert("V12", 12);
        from_abi.insert("V13", 13);
        from_abi.insert("V14", 14);
        from_abi.insert("V15", 15);
        from_abi.insert("V16", 16);
        from_abi.insert("V17", 17);
        from_abi.insert("V18", 18);
        from_abi.insert("V19", 19);
        from_abi.insert("V20", 20);
        from_abi.insert("V21", 21);
        from_abi.insert("V22", 22);
        from_abi.insert("V23", 23);
        from_abi.insert("V24", 24);
        from_abi.insert("V25", 25);
        from_abi.insert("V26", 26);
        from_abi.insert("V27", 27);
        from_abi.insert("V28", 28);
        from_abi.insert("V29", 29);
        from_abi.insert("V30", 30);
        from_abi.insert("V31", 31);
        from_abi.insert("", 0);

        //float reg
        from_abi.insert("F0", 0);
        from_abi.insert("F1", 1);
        from_abi.insert("F2", 2);
        from_abi.insert("F3", 3);
        from_abi.insert("F4", 4);
        from_abi.insert("F5", 5);
        from_abi.insert("F6", 6);
        from_abi.insert("F7", 7);
        from_abi.insert("F8", 8);
        from_abi.insert("F9", 9);
        from_abi.insert("F10", 10);
        from_abi.insert("F11", 11);
        from_abi.insert("F12", 12);
        from_abi.insert("F13", 13);
        from_abi.insert("F14", 14);
        from_abi.insert("F15", 15);
        from_abi.insert("F16", 16);
        from_abi.insert("F17", 17);
        from_abi.insert("F18", 18);
        from_abi.insert("F19", 19);
        from_abi.insert("F20", 20);
        from_abi.insert("F21", 21);
        from_abi.insert("F22", 22);
        from_abi.insert("F23", 23);
        from_abi.insert("F24", 24);
        from_abi.insert("F25", 25);
        from_abi.insert("F26", 26);
        from_abi.insert("F27", 27);
        from_abi.insert("F28", 28);
        from_abi.insert("F29", 29);
        from_abi.insert("F30", 30);
        from_abi.insert("F31", 31);

        from_abi.insert("FT0", 0);
        from_abi.insert("FT1", 1);
        from_abi.insert("FT2", 2);
        from_abi.insert("FT3", 3);
        from_abi.insert("FT4", 4);
        from_abi.insert("FT5", 5);
        from_abi.insert("FT6", 6);
        from_abi.insert("FT7", 7);
        from_abi.insert("FS0", 8);
        from_abi.insert("FS1", 9);
        from_abi.insert("FA0", 10);
        from_abi.insert("FA1", 11);
        from_abi.insert("FA2", 12);
        from_abi.insert("FA3", 13);
        from_abi.insert("FA4", 14);
        from_abi.insert("FA5", 15);
        from_abi.insert("FA6", 16);
        from_abi.insert("FA7", 17);
        from_abi.insert("FS2", 18);
        from_abi.insert("FS3", 19);
        from_abi.insert("FS4", 20);
        from_abi.insert("FS5", 21);
        from_abi.insert("FS6", 22);
        from_abi.insert("FS7", 23);
        from_abi.insert("FS8", 24);
        from_abi.insert("FS9", 25);
        from_abi.insert("FS10", 26);
        from_abi.insert("FS11", 27);
        from_abi.insert("FT8", 28);
        from_abi.insert("FT9", 29);
        from_abi.insert("FT10", 30);
        from_abi.insert("FT11", 31);

        from_abi.insert("FFLAGS", 0x001);
        from_abi.insert("FRM", 0x002);
        from_abi.insert("FCSR", 0x003);
        from_abi.insert("SSP", 0x011);
        from_abi.insert("SEED", 0x015);
        from_abi.insert("JVT", 0x017);

        from_abi.insert("SSTATUS", 0x100);
        from_abi.insert("SEDELEG", 0x102);
        from_abi.insert("SIDELEG", 0x103);
        from_abi.insert("SIE", 0x104);
        from_abi.insert("STVEC", 0x105);
        from_abi.insert("SCOUNTEREN", 0x106);
        from_abi.insert("SENVCFG", 0x10A);
        from_abi.insert("SSTATEEN0", 0x10C);

        from_abi.insert("SSCRATCH", 0x140);
        from_abi.insert("SEPC", 0x141);
        from_abi.insert("SCAUSE", 0x142);
        from_abi.insert("STVAL", 0x143);
        from_abi.insert("SIP", 0x144);
        from_abi.insert("SCTRCTL", 0x14E);
        from_abi.insert("SCTRSTATUS", 0x14F);
        from_abi.insert("SCTRDEPTH", 0x15F);

        from_abi.insert("SATP", 0x180);

        from_abi.insert("VSSTATUS", 0x200);
        from_abi.insert("VSIE", 0x204);
        from_abi.insert("VSTVEC", 0x205);
        from_abi.insert("VSSCRATCH", 0x240);
        from_abi.insert("VSEPC", 0x241);
        from_abi.insert("VSCAUSE", 0x242);
        from_abi.insert("VSTVAL", 0x243);
        from_abi.insert("VSIP", 0x244);
        from_abi.insert("VSCTRCTL", 0x24E);
        from_abi.insert("VSATP", 0x280);

        from_abi.insert("MSTATUS", 0x300);
        from_abi.insert("MSSTATUS", 0x300);
        from_abi.insert("MISA", 0x301);
        from_abi.insert("MEDELEG", 0x302);
        from_abi.insert("MIDELEG", 0x303);
        from_abi.insert("MIE", 0x304);
        from_abi.insert("MTVEC", 0x305);
        from_abi.insert("MCOUNTEREN", 0x306);
        from_abi.insert("MENVCFG", 0x30A);
        from_abi.insert("MSTATEEN0", 0x30C);
        from_abi.insert("MSTATUSH", 0x310);
        from_abi.insert("MSSTATUSH", 0x310);
        from_abi.insert("MENVCFGH", 0x31A);
        from_abi.insert("MSTATEEN0H", 0x31C);

        from_abi.insert("MCOUNTINHIBIT", 0x320);

        from_abi.insert("MHPMEVENT3", 0x323);
        from_abi.insert("MHPMEVENT4", 0x324);
        from_abi.insert("MHPMEVENT5", 0x325);
        from_abi.insert("MHPMEVENT6", 0x326);
        from_abi.insert("MHPMEVENT7", 0x327);
        from_abi.insert("MHPMEVENT8", 0x328);
        from_abi.insert("MHPMEVENT9", 0x329);
        from_abi.insert("MHPMEVENT10", 0x32A);
        from_abi.insert("MHPMEVENT11", 0x32B);
        from_abi.insert("MHPMEVENT12", 0x32C);
        from_abi.insert("MHPMEVENT13", 0x32D);
        from_abi.insert("MHPMEVENT14", 0x32E);
        from_abi.insert("MHPMEVENT15", 0x32F);
        from_abi.insert("MHPMEVENT16", 0x330);
        from_abi.insert("MHPMEVENT17", 0x331);
        from_abi.insert("MHPMEVENT18", 0x332);
        from_abi.insert("MHPMEVENT19", 0x333);
        from_abi.insert("MHPMEVENT20", 0x334);
        from_abi.insert("MHPMEVENT21", 0x335);
        from_abi.insert("MHPMEVENT22", 0x336);
        from_abi.insert("MHPMEVENT23", 0x337);
        from_abi.insert("MHPMEVENT24", 0x338);
        from_abi.insert("MHPMEVENT25", 0x339);
        from_abi.insert("MHPMEVENT26", 0x33A);
        from_abi.insert("MHPMEVENT27", 0x33B);
        from_abi.insert("MHPMEVENT28", 0x33C);
        from_abi.insert("MHPMEVENT29", 0x33D);
        from_abi.insert("MHPMEVENT30", 0x33E);
        from_abi.insert("MHPMEVENT31", 0x33F);

        from_abi.insert("MSCRATCH", 0x340);
        from_abi.insert("MSCRACTH", 0x340);
        from_abi.insert("MEPC", 0x341);
        from_abi.insert("MCAUSE", 0x342);
        from_abi.insert("MTVAL", 0x343);
        from_abi.insert("MIP", 0x344);
        from_abi.insert("MTINST", 0x34A);
        from_abi.insert("MTVAL2", 0x34B);
        from_abi.insert("MCTRCTL", 0x34E);

        from_abi.insert("HSTATUS", 0x600);
        from_abi.insert("HEDELEG", 0x602);
        from_abi.insert("HIDELEG", 0x603);
        from_abi.insert("HIE", 0x604);
        from_abi.insert("HCOUNTEREN", 0x606);
        from_abi.insert("HGEIE", 0x607);
        from_abi.insert("HENVCFG", 0x60A);
        from_abi.insert("HSTATEEN0", 0x60C);
        from_abi.insert("HENVCFGH", 0x61A);
        from_abi.insert("HSTATEEN0H", 0x61C);
        from_abi.insert("HTVAL", 0x643);
        from_abi.insert("HIP", 0x644);
        from_abi.insert("HVIP", 0x645);
        from_abi.insert("HTINST", 0x64A);
        from_abi.insert("HGATP", 0x680);
        from_abi.insert("HGEIP", 0xE12);

        from_abi.insert("MNSCRATCH", 0x740);
        from_abi.insert("MNEPC", 0x741);
        from_abi.insert("MNCAUSE", 0x742);
        from_abi.insert("MNSTATUS", 0x744);

        from_abi.insert("PMPCFG0", 0x3A0);
        from_abi.insert("PMPCFG1", 0x3A1);
        from_abi.insert("PMPCFG2", 0x3A2);
        from_abi.insert("PMPCFG3", 0x3A3);
        from_abi.insert("PMPCFG4", 0x3A4);
        from_abi.insert("PMPCFG5", 0x3A5);
        from_abi.insert("PMPCFG6", 0x3A6);
        from_abi.insert("PMPCFG7", 0x3A7);
        from_abi.insert("PMPCFG8", 0x3A8);
        from_abi.insert("PMPCFG9", 0x3A9);
        from_abi.insert("PMPCFG10", 0x3AA);
        from_abi.insert("PMPCFG11", 0x3AB);
        from_abi.insert("PMPCFG12", 0x3AC);
        from_abi.insert("PMPCFG13", 0x3AD);
        from_abi.insert("PMPCFG14", 0x3AE);
        from_abi.insert("PMPCFG15", 0x3AF);

        from_abi.insert("PMPADDR0", 0x3B0);
        from_abi.insert("PMPADDR1", 0x3B1);
        from_abi.insert("PMPADDR2", 0x3B2);
        from_abi.insert("PMPADDR3", 0x3B3);
        from_abi.insert("PMPADDR4", 0x3B4);
        from_abi.insert("PMPADDR5", 0x3B5);
        from_abi.insert("PMPADDR6", 0x3B6);
        from_abi.insert("PMPADDR7", 0x3B7);
        from_abi.insert("PMPADDR8", 0x3B8);
        from_abi.insert("PMPADDR9", 0x3B9);
        from_abi.insert("PMPADDR10", 0x3BA);
        from_abi.insert("PMPADDR11", 0x3BB);
        from_abi.insert("PMPADDR12", 0x3BC);
        from_abi.insert("PMPADDR13", 0x3BD);
        from_abi.insert("PMPADDR14", 0x3BE);
        from_abi.insert("PMPADDR15", 0x3BF);
        from_abi.insert("PMPADDR16", 0x3C0);
        from_abi.insert("PMPADDR17", 0x3C1);
        from_abi.insert("PMPADDR18", 0x3C2);
        from_abi.insert("PMPADDR19", 0x3C3);
        from_abi.insert("PMPADDR20", 0x3C4);
        from_abi.insert("PMPADDR21", 0x3C5);
        from_abi.insert("PMPADDR22", 0x3C6);
        from_abi.insert("PMPADDR23", 0x3C7);
        from_abi.insert("PMPADDR24", 0x3C8);
        from_abi.insert("PMPADDR25", 0x3C9);
        from_abi.insert("PMPADDR26", 0x3CA);
        from_abi.insert("PMPADDR27", 0x3CB);
        from_abi.insert("PMPADDR28", 0x3CC);
        from_abi.insert("PMPADDR29", 0x3CD);
        from_abi.insert("PMPADDR30", 0x3CE);
        from_abi.insert("PMPADDR31", 0x3CF);
        from_abi.insert("PMPADDR32", 0x3D0);
        from_abi.insert("PMPADDR33", 0x3D1);
        from_abi.insert("PMPADDR34", 0x3D2);
        from_abi.insert("PMPADDR35", 0x3D3);
        from_abi.insert("PMPADDR36", 0x3D4);
        from_abi.insert("PMPADDR37", 0x3D5);
        from_abi.insert("PMPADDR38", 0x3D6);
        from_abi.insert("PMPADDR39", 0x3D7);
        from_abi.insert("PMPADDR40", 0x3D8);
        from_abi.insert("PMPADDR41", 0x3D9);
        from_abi.insert("PMPADDR42", 0x3DA);
        from_abi.insert("PMPADDR43", 0x3DB);
        from_abi.insert("PMPADDR44", 0x3DC);
        from_abi.insert("PMPADDR45", 0x3DD);
        from_abi.insert("PMPADDR46", 0x3DE);
        from_abi.insert("PMPADDR47", 0x3DF);
        from_abi.insert("PMPADDR48", 0x3E0);
        from_abi.insert("PMPADDR49", 0x3E1);
        from_abi.insert("PMPADDR50", 0x3E2);
        from_abi.insert("PMPADDR51", 0x3E3);
        from_abi.insert("PMPADDR52", 0x3E4);
        from_abi.insert("PMPADDR53", 0x3E5);
        from_abi.insert("PMPADDR54", 0x3E6);
        from_abi.insert("PMPADDR55", 0x3E7);
        from_abi.insert("PMPADDR56", 0x3E8);
        from_abi.insert("PMPADDR57", 0x3E9);
        from_abi.insert("PMPADDR58", 0x3EA);
        from_abi.insert("PMPADDR59", 0x3EB);
        from_abi.insert("PMPADDR60", 0x3EC);
        from_abi.insert("PMPADDR61", 0x3ED);
        from_abi.insert("PMPADDR62", 0x3EE);
        from_abi.insert("PMPADDR63", 0x3EF);

        from_abi.insert("TSELECT", 0x7a0);
        from_abi.insert("TDATA1", 0x7a1);
        from_abi.insert("TDATA2", 0x7a2);
        from_abi.insert("TDATA3", 0x7a3);

        from_abi.insert("DCSR", 0x7b0);
        from_abi.insert("DPC", 0x7b1);
        from_abi.insert("DSCRATCH0", 0x7b2);
        from_abi.insert("DSCRATCH1", 0x7b3);

        from_abi.insert("MCYCLE", 0xb00);
        from_abi.insert("MINSTRET", 0xb02);
        from_abi.insert("MHPMCOUNTER3", 0xB03);
        from_abi.insert("MHPMCOUNTER4", 0xB04);
        from_abi.insert("MHPMCOUNTER5", 0xB05);
        from_abi.insert("MHPMCOUNTER6", 0xB06);
        from_abi.insert("MHPMCOUNTER7", 0xB07);
        from_abi.insert("MHPMCOUNTER8", 0xB08);
        from_abi.insert("MHPMCOUNTER9", 0xB09);
        from_abi.insert("MHPMCOUNTER10", 0xB0A);
        from_abi.insert("MHPMCOUNTER11", 0xB0B);
        from_abi.insert("MHPMCOUNTER12", 0xB0C);
        from_abi.insert("MHPMCOUNTER13", 0xB0D);
        from_abi.insert("MHPMCOUNTER14", 0xB0E);
        from_abi.insert("MHPMCOUNTER15", 0xB0F);
        from_abi.insert("MHPMCOUNTER16", 0xB10);
        from_abi.insert("MHPMCOUNTER17", 0xB11);
        from_abi.insert("MHPMCOUNTER18", 0xB12);
        from_abi.insert("MHPMCOUNTER19", 0xB13);
        from_abi.insert("MHPMCOUNTER20", 0xB14);
        from_abi.insert("MHPMCOUNTER21", 0xB15);
        from_abi.insert("MHPMCOUNTER22", 0xB16);
        from_abi.insert("MHPMCOUNTER23", 0xB17);
        from_abi.insert("MHPMCOUNTER24", 0xB18);
        from_abi.insert("MHPMCOUNTER25", 0xB19);
        from_abi.insert("MHPMCOUNTER26", 0xB1A);
        from_abi.insert("MHPMCOUNTER27", 0xB1B);
        from_abi.insert("MHPMCOUNTER28", 0xB1C);
        from_abi.insert("MHPMCOUNTER29", 0xB1D);
        from_abi.insert("MHPMCOUNTER30", 0xB1E);
        from_abi.insert("MHPMCOUNTER31", 0xB1F);

        from_abi.insert("MCYCLEH", 0xb80);
        from_abi.insert("MINSTRETH", 0xb82);
        from_abi.insert("MHPMCOUNTER3H", 0xB83);
        from_abi.insert("MHPMCOUNTER4H", 0xB84);
        from_abi.insert("MHPMCOUNTER5H", 0xB85);
        from_abi.insert("MHPMCOUNTER6H", 0xB86);
        from_abi.insert("MHPMCOUNTER7H", 0xB87);
        from_abi.insert("MHPMCOUNTER8H", 0xB88);
        from_abi.insert("MHPMCOUNTER9H", 0xB89);
        from_abi.insert("MHPMCOUNTER10H", 0xB8A);
        from_abi.insert("MHPMCOUNTER11H", 0xB8B);
        from_abi.insert("MHPMCOUNTER12H", 0xB8C);
        from_abi.insert("MHPMCOUNTER13H", 0xB8D);
        from_abi.insert("MHPMCOUNTER14H", 0xB8E);
        from_abi.insert("MHPMCOUNTER15H", 0xB8F);
        from_abi.insert("MHPMCOUNTER16H", 0xB90);
        from_abi.insert("MHPMCOUNTER17H", 0xB91);
        from_abi.insert("MHPMCOUNTER18H", 0xB92);
        from_abi.insert("MHPMCOUNTER19H", 0xB93);
        from_abi.insert("MHPMCOUNTER20H", 0xB94);
        from_abi.insert("MHPMCOUNTER21H", 0xB95);
        from_abi.insert("MHPMCOUNTER22H", 0xB96);
        from_abi.insert("MHPMCOUNTER23H", 0xB97);
        from_abi.insert("MHPMCOUNTER24H", 0xB98);
        from_abi.insert("MHPMCOUNTER25H", 0xB99);
        from_abi.insert("MHPMCOUNTER26H", 0xB9A);
        from_abi.insert("MHPMCOUNTER27H", 0xB9B);
        from_abi.insert("MHPMCOUNTER28H", 0xB9C);
        from_abi.insert("MHPMCOUNTER29H", 0xB9D);
        from_abi.insert("MHPMCOUNTER30H", 0xB9E);
        from_abi.insert("MHPMCOUNTER31H", 0xB9F);
        
        from_abi.insert("CYCLE", 0xc00);
        from_abi.insert("TIME", 0xc01);
        from_abi.insert("INSTRET", 0xc02);
        from_abi.insert("HPMCOUNTER3", 0xC03);
        from_abi.insert("HPMCOUNTER4", 0xC04);
        from_abi.insert("HPMCOUNTER5", 0xC05);
        from_abi.insert("HPMCOUNTER6", 0xC06);
        from_abi.insert("HPMCOUNTER7", 0xC07);
        from_abi.insert("HPMCOUNTER8", 0xC08);
        from_abi.insert("HPMCOUNTER9", 0xC09);
        from_abi.insert("HPMCOUNTER10", 0xC0A);
        from_abi.insert("HPMCOUNTER11", 0xC0B);
        from_abi.insert("HPMCOUNTER12", 0xC0C);
        from_abi.insert("HPMCOUNTER13", 0xC0D);
        from_abi.insert("HPMCOUNTER14", 0xC0E);
        from_abi.insert("HPMCOUNTER15", 0xC0F);
        from_abi.insert("HPMCOUNTER16", 0xC10);
        from_abi.insert("HPMCOUNTER17", 0xC11);
        from_abi.insert("HPMCOUNTER18", 0xC12);
        from_abi.insert("HPMCOUNTER19", 0xC13);
        from_abi.insert("HPMCOUNTER20", 0xC14);
        from_abi.insert("HPMCOUNTER21", 0xC15);
        from_abi.insert("HPMCOUNTER22", 0xC16);
        from_abi.insert("HPMCOUNTER23", 0xC17);
        from_abi.insert("HPMCOUNTER24", 0xC18);
        from_abi.insert("HPMCOUNTER25", 0xC19);
        from_abi.insert("HPMCOUNTER26", 0xC1A);
        from_abi.insert("HPMCOUNTER27", 0xC1B);
        from_abi.insert("HPMCOUNTER28", 0xC1C);
        from_abi.insert("HPMCOUNTER29", 0xC1D);
        from_abi.insert("HPMCOUNTER30", 0xC1E);
        from_abi.insert("HPMCOUNTER31", 0xC1F);
        from_abi.insert("CYCLEH", 0xc80);
        from_abi.insert("TIMEH", 0xc81);
        from_abi.insert("INSTRETH", 0xc82);
        from_abi.insert("HPMCOUNTER3H", 0xC83);
        from_abi.insert("HPMCOUNTER4H", 0xC84);
        from_abi.insert("HPMCOUNTER5H", 0xC85);
        from_abi.insert("HPMCOUNTER6H", 0xC86);
        from_abi.insert("HPMCOUNTER7H", 0xC87);
        from_abi.insert("HPMCOUNTER8H", 0xC88);
        from_abi.insert("HPMCOUNTER9H", 0xC89);
        from_abi.insert("HPMCOUNTER10H", 0xC8A);
        from_abi.insert("HPMCOUNTER11H", 0xC8B);
        from_abi.insert("HPMCOUNTER12H", 0xC8C);
        from_abi.insert("HPMCOUNTER13H", 0xC8D);
        from_abi.insert("HPMCOUNTER14H", 0xC8E);
        from_abi.insert("HPMCOUNTER15H", 0xC8F);
        from_abi.insert("HPMCOUNTER16H", 0xC90);
        from_abi.insert("HPMCOUNTER17H", 0xC91);
        from_abi.insert("HPMCOUNTER18H", 0xC92);
        from_abi.insert("HPMCOUNTER19H", 0xC93);
        from_abi.insert("HPMCOUNTER20H", 0xC94);
        from_abi.insert("HPMCOUNTER21H", 0xC95);
        from_abi.insert("HPMCOUNTER22H", 0xC96);
        from_abi.insert("HPMCOUNTER23H", 0xC97);
        from_abi.insert("HPMCOUNTER24H", 0xC98);
        from_abi.insert("HPMCOUNTER25H", 0xC99);
        from_abi.insert("HPMCOUNTER26H", 0xC9A);
        from_abi.insert("HPMCOUNTER27H", 0xC9B);
        from_abi.insert("HPMCOUNTER28H", 0xC9C);
        from_abi.insert("HPMCOUNTER29H", 0xC9D);
        from_abi.insert("HPMCOUNTER30H", 0xC9E);
        from_abi.insert("HPMCOUNTER31H", 0xC9F);

        from_abi.insert("VSTART", 0x008);
        from_abi.insert("VXSAT", 0x009);
        from_abi.insert("VXRM", 0x00A);
        from_abi.insert("VCSR", 0x00F);
        from_abi.insert("VL", 0xC20);
        from_abi.insert("VTYPE", 0xC21);
        from_abi.insert("VLENB", 0xC22);

        from_abi.insert("MVENDORID", 0xF11);
        from_abi.insert("MARCHID", 0xF12);
        from_abi.insert("MIMPID", 0xF13);
        from_abi.insert("MHARTID", 0xF14);

        Register { from_abi }
    }

    pub fn get_register_value(&self, name:Option<&String>) -> Result<i32, AsmError> {
        if let Some(s) = name {
            let r = self.from_abi.get(s.to_uppercase().as_str());
            if let Some(v) = r {
                Ok(v.clone())
            }
            else {
                let s = format!("cannot find register with name {s}");
                error_string(s.clone());
                Err(AsmError::NoFound((file!(), line!()).into(), s))
            }
        }
        else {
            Ok(0)
        }
    }

    pub fn get_register_compressed_value(&self, name:Option<&String>) -> Result<u32, AsmError> {
        if let Some(n) = name {
            match n.to_lowercase().as_str() {
                "x8" | "x9" | "x10" | "x11" | "x12" | "x13" | "x14" | "x15" |
                "s0" | "s1" | "a0" | "a1" | "a2" | "a3" | "a4" | "a5" |
                "f8" | "f9" | "f10" | "f11" | "f12" | "f13" | "f14" | "f15" |
                "fs0" | "fs1" | "fa0" | "fa1" | "fa2" | "fa3" | "fa4" | "fa5" => {
                    let v = self.get_register_value(name)? as u32;
                    Ok(v & 0b111)
                }
                _ => {
                    Err(AsmError::NotSupportedOperation((file!(), line!()).into(), format!("cannot find compressed value from register {n}")))
                }
            }
        }
        else {
            Err(AsmError::NoFound((file!(), line!()).into(), format!("need register name to get compressed value")))
        }
    }

    pub fn is_compact_reg(&self, name:Option<&String>) -> bool {
        self.get_register_compressed_value(name).is_ok()
    }

    pub fn is_register_name<S>(&self, name:S) -> bool 
        where S : AsRef<str> {
        let s = name.as_ref().to_uppercase();
        self.from_abi.contains_key(s.as_str())
    }

    pub (crate) fn is_integer_register_name<S: AsRef<str>>(name:S) -> bool {
        let normalized = name.as_ref().trim().to_ascii_uppercase();
        (normalized.starts_with('X') && Self::has_numeric_suffix(&normalized, 1))
            || matches!(normalized.as_str(),
                "ZERO" | "RA" | "SP" | "GP" | "TP" | "FP"
                | "T0" | "T1" | "T2" | "T3" | "T4" | "T5" | "T6"
                | "S0" | "S1" | "S2" | "S3" | "S4" | "S5" | "S6"
                | "S7" | "S8" | "S9" | "S10" | "S11"
                | "A0" | "A1" | "A2" | "A3" | "A4" | "A5" | "A6" | "A7")
    }

    /// Returns `true` if `name` refers to a floating-point register
    /// (F0–F31, FT0–FT11, FS0–FS11, FA0–FA7).
    pub fn is_float_register_name<S>(name: S) -> bool
    where
        S: AsRef<str>,
    {
        let normalized = name.as_ref().trim().to_ascii_uppercase();
        (Self::has_numeric_suffix(&normalized, 1) && normalized.starts_with('F'))
            || matches!(
                normalized.as_str(),
                "FT0" | "FT1" | "FT2" | "FT3" | "FT4" | "FT5" | "FT6" | "FT7"
                    | "FT8" | "FT9" | "FT10" | "FT11"
                    | "FS0" | "FS1" | "FS2" | "FS3" | "FS4" | "FS5" | "FS6" | "FS7"
                    | "FS8" | "FS9" | "FS10" | "FS11"
                    | "FA0" | "FA1" | "FA2" | "FA3" | "FA4" | "FA5" | "FA6" | "FA7"
            )
    }

    /// Returns `true` if `name` refers to a vector register (V0–V31).
    pub fn is_vector_register_name<S>(name: S) -> bool
    where
        S: AsRef<str>,
    {
        let normalized = name.as_ref().trim().to_ascii_uppercase();
        Self::has_numeric_suffix(&normalized, 1) && normalized.starts_with('V')
    }

    /// Retrun 'true' if 'name' refers to csr register
    pub fn is_csr_register_name<S>(name: S) -> bool
    where   S: AsRef<str>,
    {
        let normalized = name.as_ref().trim().to_ascii_uppercase();
        if (normalized.starts_with("PMPCFG") && normalized["PMPCFG".len()..].parse::<u8>().is_ok_and(|n| n <= 15))
            || (normalized.starts_with("PMPADDR") && normalized["PMPADDR".len()..].parse::<u8>().is_ok_and(|n| n <= 63))
            || (normalized.starts_with("MHPMEVENT") && normalized["MHPMEVENT".len()..].parse::<u8>().is_ok_and(|n| (3..=31).contains(&n)))
            || (normalized.starts_with("MHPMCOUNTER") && normalized.strip_suffix('H').unwrap_or(&normalized)["MHPMCOUNTER".len()..].parse::<u8>().is_ok_and(|n| (3..=31).contains(&n)))
            || (normalized.starts_with("HPMCOUNTER") && normalized.strip_suffix('H').unwrap_or(&normalized)["HPMCOUNTER".len()..].parse::<u8>().is_ok_and(|n| (3..=31).contains(&n)))
        {
            return true;
        }
        matches!(
            normalized.as_str(),
            "SSTATUS" | "SEDELEG" | "SIDELEG" | "SIE" | "STVEC" | "SCOUNTEREN" | "SENVCFG" | "SSTATEEN0"
                | "SSCRATCH" | "SEPC" | "SCAUSE" | "STVAL" | "SIP" | "SCTRCTL" | "SCTRSTATUS" | "SCTRDEPTH"
                | "SATP"
                | "VSSTATUS" | "VSIE" | "VSTVEC" | "VSSCRATCH" | "VSEPC" | "VSCAUSE" | "VSTVAL" | "VSIP" | "VSCTRCTL" | "VSATP"
                | "HSTATUS" | "HEDELEG" | "HIDELEG" | "HIE" | "HCOUNTEREN" | "HGEIE" | "HENVCFG" | "HENVCFGH"
                | "HSTATEEN0" | "HSTATEEN0H" | "HTVAL" | "HIP" | "HVIP" | "HTINST" | "HGATP" | "HGEIP"
                | "MSTATUS" | "MSSTATUS" | "MISA" | "MEDELEG" | "MIDELEG" | "MIE" | "MTVEC" | "MCOUNTEREN" | "MSTATUSH" | "MSSTATUSH"
                | "MENVCFG" | "MENVCFGH" | "MSTATEEN0" | "MSTATEEN0H"
                | "MSCRATCH" | "MSCRACTH" | "MEPC" | "MCAUSE" | "MTVAL" | "MIP" | "MTINST" | "MTVAL2" | "MCTRCTL"
                | "MNSCRATCH" | "MNEPC" | "MNCAUSE" | "MNSTATUS"
                | "MCOUNTINHIBIT"
                | "TSELECT" | "TDATA1" | "TDATA2" | "TDATA3"
                | "DCSR" | "DPC" | "DSCRATCH0" | "DSCRATCH1"
                | "MCYCLE" | "MINSTRET" 
                | "MCYCLEH" | "MINSTRETH"
                | "CYCLE"  |  "TIME"  |  "INSTRET"
                | "CYCLEH"  |  "TIMEH"  |  "INSTRETH"
                | "MVENDORID"  |  "MARCHID"  |  "MIMPID"  |  "MHARTID"
                | "FFLAGS" | "FRM" | "FCSR" | "SSP" | "SEED" | "JVT"
                | "VSTART" | "VXSAT" | "VXRM" | "VCSR" | "VL" | "VTYPE" | "VLENB"
        )
    }

    fn has_numeric_suffix(name: &str, prefix_len: usize) -> bool {
        name.len() > prefix_len && name[prefix_len..].chars().all(|ch| ch.is_ascii_digit())
    }
}

#[cfg(test)]
mod tests {
    use super::Register;

    #[test]
    fn is_csr_register_name_matches_every_csr_in_register_map() {
        let reg = Register::new();
        for key in reg.from_abi.keys() {
            let is_non_csr = key.is_empty()
                || Register::is_integer_register_name(key)
                || Register::is_float_register_name(key)
                || Register::is_vector_register_name(key)
                || *key == "PC";
            assert_eq!(
                Register::is_csr_register_name(key),
                !is_non_csr,
                "CSR predicate mismatch for '{key}'"
            );
            assert_eq!(
                Register::is_csr_register_name(key.to_ascii_lowercase()),
                !is_non_csr,
                "Lowercase CSR predicate mismatch for '{key}'"
            );
        }
        assert!(Register::is_csr_register_name("seed"));
        assert!(Register::is_csr_register_name("hpmcounter3"));
        assert!(Register::is_csr_register_name("hpmcounter31"));
        assert!(Register::is_csr_register_name("hpmcounter3h"));
        assert!(Register::is_csr_register_name("hpmcounter31h"));
        assert!(!Register::is_csr_register_name("hpmcounter2"));
        assert!(!Register::is_csr_register_name("hpmcounter32"));
    }
}
