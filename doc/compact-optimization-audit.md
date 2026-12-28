# Compact optimization audit

Tracks [NomoLynx/test_code_data#19](https://github.com/NomoLynx/test_code_data/issues/19).
The inspected upstream baseline is `f2b6e8c9bc34e3a40d698095951fead77ac4c353`.
Changes belong to this library, not the compiler snapshot in `test_code_data/tooling`.

> **2026-12-27 status refresh:** this document remains a compact-optimizer
> audit, not the current full ISA inventory. Historical counts below describe
> the 2026-11-28 baseline. At the current audited source commit, the scalar
> opcode table has 331 rows and instruction metadata has 620 rows; additional
> specialized and vector emitters are not fully represented by either count.
> The Zc targets formerly listed below as missing are now implemented in
> `src/r5asm/zc_instructions.rs` and documented as implemented in the full
> instruction audit. The current library regression run
> (`cargo test --lib -- --test-threads=1`) completed with 196 passed and 0
> failed on 2026-12-27; historical BF16 failure notes below describe the
> original baseline rather than the current suite.

Normative sources:

- [C version 2.0, edition v20260120](https://docs.riscv.org/reference/isa/v20260120/unpriv/c-st-ext.html)
- [Zc version 1.0.0, edition v20260120](https://docs.riscv.org/reference/isa/v20260120/unpriv/zc.html)

## Metadata contract

`has_compact_equ()` is generated from `compact_equ` in
[`opcode.csv`](../src/r5asm/opcode/opcode.csv), using
[`opcode_col.csv`](../src/r5asm/opcode/opcode_col.csv). It describes a potential
architectural equivalent, not permission to compress every operand or proof
that a missing target instruction has been implemented.

Only existing CSV values are corrected. No rows are added, removed or reordered.
Instruction sizes and opcode/funct fields are unchanged.

## Existing C equivalents

All target rows below already exist. Integer C instructions require C/Zca;
single-precision transfers require RV32 F+C/Zcf; double-precision transfers
require D+C/Zcd. A target's legal operands and width must still be checked.

| Base row | Existing compressed equivalents | Width | Baseline flag |
| --- | --- | --- | --- |
| LUI | C.LUI | RV32/RV64 | FALSE |
| ADDI | C.ADDI, C.LI, C.NOP, C.MV, C.ADDI16SP, C.ADDI4SPN | RV32/RV64 | FALSE |
| ANDI | C.ANDI | RV32/RV64 | FALSE |
| SLLI | C.SLLI | RV32/RV64 | FALSE |
| SRLI | C.SRLI | RV32/RV64 | FALSE |
| SRAI | C.SRAI | RV32/RV64 | FALSE |
| ADD | C.ADD, C.MV | RV32/RV64 | FALSE |
| SUB | C.SUB | RV32/RV64 | FALSE |
| XOR | C.XOR | RV32/RV64 | FALSE |
| OR | C.OR | RV32/RV64 | FALSE |
| AND | C.AND | RV32/RV64 | FALSE |
| EBREAK | C.EBREAK | RV32/RV64 | FALSE |
| LW | C.LW, C.LWSP | RV32/RV64 | TRUE |
| SW | C.SW, C.SWSP | RV32/RV64 | FALSE |
| JAL | C.J; C.JAL with rd=x1 | both; C.JAL RV32 only | FALSE |
| JALR | C.JR, C.JALR | RV32/RV64 | FALSE |
| BEQ | C.BEQZ | RV32/RV64 | FALSE |
| BNE | C.BNEZ | RV32/RV64 | FALSE |
| ADDIW | C.ADDIW | RV64 | FALSE |
| ADDW | C.ADDW | RV64 | FALSE |
| SUBW | C.SUBW | RV64 | FALSE |
| LD | C.LD, C.LDSP | RV64 | TRUE |
| SD | C.SD, C.SDSP | RV64 | FALSE |
| FLW | C.FLW, C.FLWSP | RV32 | TRUE |
| FSW | C.FSW, C.FSWSP | RV32 | FALSE |
| FLD | C.FLD, C.FLDSP | RV32/RV64 | TRUE |
| FSD | C.FSD, C.FSDSP | RV32/RV64 | FALSE |

The 23 FALSE values above become TRUE. FLH becomes FALSE: neither audited
standard defines C.FLH. The four valid pre-existing TRUE values remain TRUE.

## Zc targets formerly tracked as missing

The following architectural mnemonics are now present in the grammar,
metadata, regression tests, and `src/r5asm/zc_instructions.rs`. Their
implementation is separate from the optimizer contract: the optimizer must
not select a conversion until its operand and safety rules are explicitly
accepted.

| Implemented mnemonic | CSV/table key concept | Base instruction / expansion | Requirements |
| --- | --- | --- | --- |
| `c.lbu` | CLBU | LBU | Zcb, compact GPRs, byte offset 0..3 |
| `c.lh` | CLH | LH | Zcb, compact GPRs, offset 0 or 2 |
| `c.lhu` | CLHU | LHU | Zcb, compact GPRs, offset 0 or 2 |
| `c.sb` | CSB | SB | Zcb, compact GPRs, byte offset 0..3 |
| `c.sh` | CSH | SH | Zcb, compact GPRs, offset 0 or 2 |
| `c.zext.b` | CZEXTB | ANDI rd,rd,255 | Zcb, compact GPR |
| `c.sext.b` | CSEXTB | SEXTB | Zcb+Zbb, compact GPR |
| `c.zext.h` | CZEXTH | ZEXTH | Zcb+Zbb, compact GPR |
| `c.sext.h` | CSEXTH | SEXTH | Zcb+Zbb, compact GPR |
| `c.zext.w` | CZEXTW | ADDUW rd,rd,x0 | RV64 Zcb+Zba, compact GPR |
| `c.mul` | CMUL | MUL rd,rd,rs2 | Zcb+M/Zmmul, compact GPRs |
| `c.not` | CNOT | XORI rd,rd,-1 | Zcb, compact GPR |
| `cm.push` | CMPUSH | stack adjustment and register stores | Zcmp, register-list/stack contract |
| `cm.pop` | CMPOP | register loads and stack adjustment | Zcmp, register-list/stack contract |
| `cm.popret` | CMPOPRET | pop and return sequence | Zcmp, return/fault contract |
| `cm.popretz` | CMPOPRETZ | pop, clear a0 and return | Zcmp, return/fault contract |
| `cm.mva01s` | CMMVA01S | two saved-register-to-argument moves | Zcmp, saved-register mapping |
| `cm.mvsa01` | CMMVSA01 | two argument-to-saved-register moves | Zcmp, distinct destinations |
| `cm.jt` | CMJT | table-based jump | Zcmt+Zicsr, configured executable JVT |
| `cm.jalt` | CMJALT | table-based jump and link | Zcmt+Zicsr, configured executable JVT |

The eleven additional existing base flags are LBU, LH, LHU, SB, SH, SEXTB,
SEXTH, ZEXTH, ADDUW, MUL and XORI. ANDI already has a C equivalent.
Zcmp/Zcmt are not single-instruction mnemonic substitutions and conflict with
Zcd encodings. They require separately reviewed implementation and profiles.

Legacy CLQ/CLQSP/CSQ/CSQSP and shift-by-64 rows are not a claim of current
RV128 implementation support. Current source separately implements the Zcmop
and Zclsd instruction forms; the compact optimizer still has no RV128
acceptance claim.

## Safety and scope

- The process-global `OPTIMIZE_TO_COMPACT_CODE` opt-in remains FALSE by default.
  Enable it only for a target supporting the required C/F/D instructions.
- Conversion uses the configured `build_target`: 4 for RV32, 8 for RV64.
  The original public no-target conversion helper uses the RV64 default.
- Check register classes and numeric IDs, not spelling equality between ABI
  names and x-register names. Preserve source locations when operands move.
- Preserve signed immediates and byte offsets. Scale/scatter only during
  encoding, and emit exactly two bytes for supported compressed instructions.
- Keep relocation-bearing instructions and symbolic control transfers in
  their original form. This repair does not add branch relaxation.
- Expand pseudo/call instructions before compaction. A numeric control
  displacement targeting an existing instruction freezes that original span,
  preserving its byte displacement and landing instruction. Other raw
  displacements retain their declared byte contract, including the explicitly
  optimized-only fixture.
- Keep assembler-generated PLT0/PLT entries at their declared 32-/16-byte
  sizes by emitting their instructions without compaction. Ordinary user
  snippets retain the existing opt-in behavior.
- Do not introduce reserved encodings or substitute microarchitectural HINTs
  for ordinary instructions. Explicit legal HINT encodings remain distinct
  from optimization eligibility.
- Preserve mixed-width instruction/label offsets and mark actual compressed
  ELF output with EF_RISCV_RVC.

## Validation boundaries

Host regressions must exercise actual conversion and emission, including
all 42 current C spellings, signed/scaled boundaries, reserved controls,
width restrictions, ABI aliases, pseudo expansion and labels.

Native acceptance additionally requires library-built ELF executed in QEMU
with observed exit 42 or 142. GNU assembly is not library acceptance.

The baseline's wildcard dependency resolution selects Syn 3, incompatible
with the sibling macro source. Validation uses a compatible **local-only**
Pest/Syn lock; no dependency-crate source or upstream lockfile fix is included.
The baseline ELF writer emits ELF64 only. RV32 checks are encoding/host
evidence, not RV32 native acceptance. ELF32 support is a separate follow-up.

## Observed validation

Validated on 2026-11-28 UTC with the installed Rust 1.99.1 toolchain
(`cargo +stable`), the local compatible dependency resolution, and QEMU 8.2.2
user-mode `qemu-riscv64 -cpu rv64`. This does not claim a run under the
repository's separately pinned Rust 1.88 toolchain.

| Check | Observed result |
| --- | --- |
| CSV integrity | 318 unchanged rows/order; 35 compact-equivalent flag corrections; no other fields changed |
| Focused host regressions | 8 passed; all 42 current C spellings round-trip through conversion/parser/emitter |
| Signed CI fields | 512 exact register/immediate combinations checked across RV32/RV64 |
| Unchanged upstream host suite with staged fixtures | 80 passed, 3 BF16 failures |
| Repaired host suite with the identical fixture inputs | 88 passed, the same 3 BF16 failures |
| General RV64 fixture, optimization on | Library-built ELF64, 75 compressed instructions, 362 text bytes, guest exit 42 |
| Identical general RV64 fixture, optimization off | Library-built ELF64, 128 ordinary instructions, 512 text bytes, guest exit 42 |
| Literal forward/backward control fixture, optimization on | Library-built ELF64, 11 compressed instructions, 74 text bytes, guest exit 42 |

The general fixture initializes its memory arena and poisons load destinations
so skipped transfers cannot inherit expected values. Actual ELF inspection
confirmed two-/four-byte instruction boundaries and EF_RISCV_RVC only in the
compressed outputs. The measured general-fixture text reduction is 29.30%;
it is not a workload-wide compression guarantee.

These unchanged baseline failures remain outside this repair:

- `assembler::tests::build_bfloat16_support_unit_test`
- `meta::instruction_register_meta::tests::test_half_precision_conversion_selectors`
- `tests::test_bfloat16_conversion_encoding`

The exact BF16 expected/actual encodings and selector mismatch reproduce on
the unchanged baseline. No BF16 expectation, input or opcode field is changed.
Earlier attempts, actual ELF/source/builder hashes and raw exits are retained
in the local validation evidence, not embedded in immutable fixtures.

## PR review follow-up

The review's `vsetvli` error reproduced during actual ELF generation with
optimization **disabled**. The new ELF-flag scan had used scalar opcode lookup
for RVV instructions, despite their separate vector emitter. It now skips that
instruction family before scalar lookup; unknown scalar errors remain visible.
An actual-ELF regression covers vector-only and both vector/compressed orderings,
with optimization off/on.

Full-corpus testing additionally exposed fixed-PLT size mismatches and
`unit_tests/jal2.s` returning 0 after compaction moved the landing instruction
of its literal `j 16`. Both defects have failing-before/passing-after
regressions. PLT templates use explicit fixed-width emission without changing
the process-global flag. Numeric spans retain their original layout rather
than silently retargeting an immediate. One shared register table per pass
also avoids repeated allocation in dense generated sources.

### Complete existing corpus

The clean `test_code_data` base `4a6054c628af28a0d7f2623bbfe54f4947b8a57a`
contains **170 tracked assembly sources and three manifests**, with no missing
tracked inputs. Five source members are compiled through the three manifests;
the remaining 165 sources use their standalone/library routes. This gives
**168 build groups**, with real companions preserved.

| Library / optimization | Successful build groups | Observed native exit 42/142 |
| --- | ---: | ---: |
| Unchanged upstream / off | 168 / 168 | 143 / 144 |
| Unchanged upstream / on | 168 / 168 | 107 / 144 |
| Repaired upstream / off | 168 / 168 | 143 / 144 |
| Repaired upstream / on | 168 / 168 | 143 / 144 |

There are **zero new build failures, zero same-mode native regressions and
zero compact-on failures among accepted baseline-off programs**.
The 144 native cases include 141 non-interactive RV64 unit/vector/spill cases
and all three real manifest programs. The shared-library manifest uses the
corresponding lane's actual `lib0.so`; the multi-source and state-diagram
manifests each return 42 in all four lanes. Other libraries/demos and the
three explicitly RV32 generated sources have separate build-only evidence.
The ELF64-only writer is still not an RV32-native acceptance route.

Runtime used existing QEMU8.2.2 with
`rv64,v=true,vlen=128,elen=64,zfh=true,zfhmin=true,zicond=true` and the existing
RISC-V runtime library prefix. Enabling the available Zicond property corrected
an initially missing target feature without changing code or installing tools.
The scalar-crypto fixture additionally enables its declared
`zbkb,zbkx,zknd,zkne,zknh,zksh` properties and returns 42 in all four lanes.
Its earlier non-acceptance under the generic CPU profile remains preserved.
The unchanged BF16 fixture still has a non-accepted guest outcome; it is not
normalized to a pass.

All ten focused library tests and the separate fixed-PLT integration test pass.
The complete library host suite has **90 passing tests and the same three
pre-existing BF16 failures** listed above. The same installed Rust/local-only
lock arrangement is used; no dependency source, committed lockfile or tooling
snapshot is changed.

Builds use two workers, a 45-second per-build bound and a 1,500-second attempt
budget. Guests use a 12-second bound. Earlier failed attempts, including the
dense-source timeout, remain preserved. Unchanged baseline source-build results
are reused only with matching exact checkout/companion hashes; final repaired
groups are freshly rebuilt. Manifest retry corrected the validation driver's
Windows extended-path handling, not the fixture or production library.

### Fixture ownership

Both assembly sources are removed from this library and moved unchanged in
[NomoLynx/test_code_data#20](https://github.com/NomoLynx/test_code_data/pull/20).
The committed Git blobs are byte-for-byte equal to this PR's earlier versions:

| Source | Committed Git-blob SHA256 |
| --- | --- |
| compact_native.s | `55ee0b8df1087564e15a57e02a15a11ece340896513554a187a143d567c8ecda` |
| compact_native_offsets.s | `2ca30c6b734adf444f756d1fe729de3119663fbb8772873cbbfaed1d874076ee` |

Windows working-copy hashes and actual compiled input hashes are recorded
separately because existing Git newline attributes can affect checkout bytes.
All three final moved-fixture executions still return 42. The example refuses
the literal-offset fixture with optimization off before producing an ELF.
