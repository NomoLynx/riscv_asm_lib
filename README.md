# riscv_asm_lib

A Rust library for assembling RISC-V assembly source into ELF outputs and for building small firmware, runtime, and linker-oriented projects from both single-file and multi-file assembly layouts.

This crate is designed around a practical, project-focused assembler workflow: parse instructions, expand pseudo-ops, apply linker data, and emit either executables or shared objects. It is also used as a code-generation back end for state-machine and data-driven project setups.

This project uses a diagram-to-code workflow and depends on [rust_macro_internal](https://github.com/NomoLynx/rust_macro_internal) during the build. If you want to inspect the project diagrams, install a Markdown/Mermaid previewer in your editor (for example VS Code).

Current crate version: **0.9.0**

## Latest status

The current codebase includes the following updates and fixes:

- **2027-01-01**: Static executables, whether assembled directly or linked from objects, now carry section headers and a `.symtab` with function sizes from `.size`, as GNU `ld` output does. `strip_symbols` or `link_objects_stripped` omits them.
- **2026-12-31**: Added `htif_exit <imm>` / `htif_exit <reg>` macros that end bare-metal HTIF programs with the given exit code on RV32 and RV64.
- **2026-12-27**: Refreshed the instruction audit against source and the official
  RISC-V 2026-01-20 ISA corpus. Current coverage includes `Q`, `H`, the
  RV32 scalar-crypto forms, extended atomics/CMO/CFI/hint families, and the
  official base-`V` mnemonic corpus in the pattern-driven vector parser/emitter.
- **2026-12-14**: Added opt-in bare-metal HTIF protocol linker support (`enable_htif` / `htif`), automatically synthesizing 64-byte-aligned 8-byte `tohost` and `fromhost` `.data` symbols, keeping `.globl` builds on the static `ET_EXEC` path, and emitting static `.symtab`/`.strtab` section tables for both ELF64 (RV64) and ELF32 (RV32).
- **2026-12-13**: Updated coverage documentation for Chapter 28 `Zc` code-size reduction instructions, Chapter 29 bit-manipulation support, and the expanded Chapter 30 RVV vector instruction families.
- **2026-12-05**: Reworked compact label resolution so branch and jump targets remain correct after instruction widths change; fixed fixed-width PLT behavior and cached instruction-register metadata lookups for faster repeated queries.
- **2026-12-03**: Merged the compact/C-extension implementation and added branch-label re-resolution plus ELF fixed-layout regressions.
- **2026-11-28**: Completed full-corpus compact-validation coverage for 168 assembly build groups, including RV64 native QEMU checks and fixed PLT-layout comparisons.
- **2026-10-25**: README and API docs refreshed to reflect the shipping feature set: multi-file builds, `INI` and Markdown-driven data integration, Mermaid state-machine generation, bit-manip support, and shared-library output.
- **2026-10-07**: Added Mermaid-driven state-machine code generation from a `stateDiagram-v2` input.
- **2026-10-03**: Added INI-driven multi-source project builds via `ASMSolution`, with relative path resolution from the INI folder and compatibility with the original single-file assembler APIs.
- **2026-03-29**: Added RV64 `Zbb` word-form support (`clzw`, `ctzw`, `cpopw`, `rolw`, `rorw`, `roriw`).
- **Recent bug fixes**: improved multi-file path handling, data-file discovery, dynamic/shared-library output behavior, and symbol/linking edge cases that affected larger assembly projects.

---

## What this library can do

- Parse and validate RISC-V assembly text using a Pest grammar. Supports
  scoped numeric label references such as `1b` and `1f` in instruction
  operands (including `%pcrel_lo(1b)`), ordinary `.L` local symbols, and
  GNU-precedence integer expressions in base load/store displacements
  and selected immediate operands. With numeric immediate operands,
  GNU `add`, `and`, `sll`, and `srl` assemble as `addi`, `andi`, `slli`,
  and `srli`; their register forms are unchanged. A semicolon can separate
  statements on the same line; it remains literal in strings and does not
  terminate a `#` comment.
- RV64 relocatable objects preserve explicit `%pcrel_lo(anchor)` operands
  on indirect `jalr`/`jr`; direct ELF assembly rejects those forms.
  Single-operand `.p2align` sets power-of-two layout alignment with zero
  data padding or whole 4-byte NOPs in executable code.
- GNU `.macro`/`.endm` supports statement-start calls with positional integer
  literal arguments, `\parameter` substitution outside quoted text, and nested
  `.if`/`.ifeq`/`.ifne` with `.else`/`.endif` in the body. Macro bodies do not
  expand other macro calls. Generated instructions retain the invocation as
  their diagnostic source.
- `.section .srodata.cst8,"aM",@progbits,8` maps to read-only data. The
  native linker preserves data and alignment but does not deduplicate entries.
- Emit ELF binaries for executables and shared libraries.
- Link bare-metal HTIF executables for RV32 (`ELF32`) and RV64 (`ELF64`) with automatic 64-byte-aligned `tohost`/`fromhost` `.data` allocation and static `.symtab`/`.strtab` emission.
- Expand pseudo-instructions into real instructions during a second-round pass.
- Support multi-file assembly projects through `ASMSolution` and INI configuration.
- Read Markdown data tables into `.data` sections with `.data.md` helpers.
- Generate assembly from Mermaid state diagrams.
- Support `Zba`, `Zbb`, `Zbs`, `F`, `D`, and main integer/CSR instruction families.
- Expose a C-friendly crate interface for embedding from native tooling.

### Linker relaxation

Relaxation is enabled by default. Symbolic `call` and `tail`, including calls
across `.text` sections and to external PLT entries, use a single `jal` when
reachable and an `auipc`/`jalr` pair otherwise. The fixed-point layout also
widens automatically compressed branches and jumps when their targets move
out of range. PLT stubs always retain fixed-width instructions.

Use `.option norelax` to retain two-instruction `call`/`tail` sequences,
including literal-offset forms; `.option relax` re-enables relaxation.
These directives apply in source order across sections, and `.option push` /
`.option pop` save and restore the relaxation state. An unmatched pop is an error.
This does not disable independent assembler compression. Hand-written
`auipc`/`jalr` pairs are never folded.

Relocatable objects relax calls within one source file while assembling. Other
`call`/`tail` pairs carry `R_RISCV_CALL_PLT` with `R_RISCV_RELAX`, and the object
linkers shorten them, and those in GNU-built objects, to `jal` when in range.
Text with such pairs is emitted as GNU `as` does: `R_RISCV_ALIGN` with worst-case
padding and relocations for in-section branches, so GNU `ld` can link it too.
Pairs that a literal PC-relative offset crosses are left unmarked.

`la`, `lla` and symbol loads and stores also mark their pairs. In a static link
where `_start` loads `__global_pointer$` into `gp`, or with the `main` entry stub
(which then loads it), a marked pair addressing data within 2 KiB of
`__global_pointer$` becomes `gp`-relative. Like GNU `as` output, such objects
therefore expect `_start` to set `gp` under GNU `ld`; hand-written startup code
should load it inside `.option norelax`.

RV64 relocatable objects accept `.weak symbol[, ...]`. The static object
linker uses a strong definition when present and resolves an undefined weak
reference to zero. References to a weak definition in the same object remain
relocatable. Use the relocatable object path for `.weak`; direct ELF assembly
does not support it.

`static_archive::extract_archive` resolves one archive at its position on the
link line. Use `extract_archive_group` to rescan an ordered group to a fixed
point when archives depend on each other. It returns the originating archive
index and member name for each appended object. Neither operation pulls a
member solely for an undefined weak reference. `object_linker::defined_globals`
reports the same winning definitions used by the linker.

Floating-point conversions accept the legal rounding options `rne`, `rtz`,
`rdn`, `rup`, `rmm` and `dyn`. Atomic/vector options such as `aq`, `aqrel`,
`rel` and `v0.t` are not rounding modes and are rejected on conversions rather
than silently using the default encoding. Existing two-operand conversion
forms retain their previous behavior.

### Segment layout

Loadable segments sit on separate pages. The object linkers pack their file
bytes: each segment's address shares its file offset's position within a page.
As with GNU `ld`, data is then not page aligned, so code that needs that must
say `.align 12`. Data and read-only data keep at least 64-byte alignment and any
larger `.align`.

Whole-program builds keep page-aligned segments by default, which hand-written
programs may rely on (for example for page tables at the start of `.data`). Set
`CodeGenConfiguration::set_pack_load_segments(true)`, or the
`PACK_LOAD_SEGMENTS` default, to pack them too. `--htif` images and linker
scripts always keep their addresses.

---

## Quick start

### Build the crate

```bash
cd CLR/riscv_asm_lib
cargo build
```

### Parse a simple assembly fragment

```rust
use riscv_asm_lib::r5asm::assembler::parse_asm_use_default_config;

let src = r#"
.text
.global _start
_start:
    addi a0, zero, 42
    ecall
"#;

let program = parse_asm_use_default_config(src).expect("assembly failed");
```

### Parse with custom configuration

```rust
use riscv_asm_lib::r5asm::{
    assembler::parse_asm,
    code_gen_config::CodeGenConfiguration,
};

let mut config = CodeGenConfiguration::default();
config.reset_replace_pseudo_code();
config.reset_generate_bin_and_code();

let src = r#"
.text
.global _start
_start:
    li a0, 42
    ecall
"#;

let program = parse_asm(src, &mut config).expect("assembly failed");
```

---

## Unified build reports

The existing assembly/snippet/manifest entry points retain their signatures and
return types. They now use one build-scoped diagnostic pipeline internally.
Nested assembler calls reuse their owning build. Independent builds do not
reconfigure the process logger or share output filenames.

Use the report-enabled APIs for structured diagnostics and optional persistent
output:

```rust
use riscv_asm_lib::r5asm::{
    assembler::build_asm_with_report,
    code_gen_config::CodeGenConfiguration,
    diagnostics::ReportOptions,
};

let options = ReportOptions {
    report_root: Some("build-reports".into()),
    trace: true,
    artifacts: true,
    ..ReportOptions::default()
};
let outcome = build_asm_with_report(
    "program.s", "program.elf", &mut CodeGenConfiguration::default(), &options,
);
// Inspect the report even when assembly or a requested report sink failed.
let report = &outcome.report;
let directory = &outcome.report_directory;
outcome.result?;
# Ok::<(), riscv_asm_lib::r5asm::asm_error::AsmError>(())
```

Also available: `build_with_report`, `parse_asm_with_report`,
`build_asm_from_ini_with_report`, `build_asm_solution_to_file_with_report`,
and `build_asm_snippet_with_report`. `diagnostics::in_context` contributes events
to a caller-owned `core_utils::diagnostics::BuildContext` without finishing it;
this is the integration boundary for compiler passes and allocator statistics.
Domain error types and optimization policies remain separate.

An executable example supports single sources and manifests:

```powershell
cargo run --locked --example report_build -- program.s program.elf build-reports --trace --artifacts
```

Each explicit report run creates a unique `<report-root>/<build-id>/` directory
with `events.jsonl`, `summary.json`, and optional `artifacts/`. With no report
root, reports stay in memory. Artifacts require an explicit root. Legacy entry
points render diagnostics/status to the console; report APIs are quiet unless
`console` is requested.
Assembly messages are no longer duplicated into the process-global
`logs/app.log`; select a report root to persist them. Other `core_utils` users
outside an assembly scope retain their existing logging behavior.

**Intentional debug-output change:** builds no longer overwrite
`linker_debug.md`, `text_section_debug.s`, or `temp.s` in the working/output
directory. Request `ReportOptions::artifacts` to collect linker maps, final
assembly, and companion-expanded assembly under the report directory. The old
`generate_bin_and_code` configuration accessor remains API-compatible but no
longer authorizes fixed-name filesystem side effects.

Schema v1 events include build/sequence/parent identities, component and phase,
event kind, severity/code when applicable, source span, a separate implementation
location, and structured details. Pass events record outcome and elapsed time.
Detailed expansion, compaction, branch-resolution/relaxation, and section-layout
events are opt-in. The final ELF event records actual output size, not a runtime
instruction count. Reporting does not change emitted code or enable optimization.

Input coordinates use UTF-8 byte offsets, 1-based lines/Unicode-character columns,
and half-open spans. Manifest sources retain their original file coordinates.
Generated companion sources reference their original container span; precise
Markdown-cell/JSON-property mappings are not invented. Expanded instructions
retain their originating assembly item. A diagnostic is recorded once at the
owning build boundary; lower-level error-helper messages become its local context.
Malformed existing companions now fail explicitly instead of being silently
discarded; a CSV companion without a configured CSV action still generates no
data, but reports a warning. Companion discovery distinguishes optional
absence from wrong path types and directory/entry I/O failures.

Returned reports retain the assembly error and any reporting failures separately.
A requested sink failure makes an otherwise successful operation return an error;
an existing assembly error is not replaced. A report directory may be partial
after an I/O failure: inspect `reporting_failures`, not merely directory existence.
Input-reachable duplicate branch symbols, missing external-version metadata, and
ELF serialization errors use checked paths in the build pipeline. Existing
infallible low-level APIs keep their compatibility behavior and offer checked
alternatives (`get_single_label_offset_checked`, `try_insert_external_function`,
`try_insert_external_functions`, `try_to_bytes`).

Exports default to source IDs instead of paths, omit file contents, raw legacy
error/debug context, and payload fields named `source_text`, `source_excerpt`,
or ending in `_source_text`. `ExportOptions` explicitly enables paths/source text
for trusted local use. Diagnostic text and payloads may still contain identifiers,
literals, and operational metadata: this is not a general secret scrubber.
Review exports before sharing. Debug artifacts contain code/data by explicit
request and are not redacted. There is no upload, model dependency, automatic
repair, or change to the QEMU guest-exit acceptance rules.

The scoped legacy-log bridge is synchronous and thread-local; its guards restore
the parent on exit. Work on another thread must explicitly enter the desired
context. Outside a build scope `core_utils` logging behavior is unchanged.

## Multi-file project builds

The assembler supports building more than one assembly source file through `ASMSolution` and INI-based project configuration.

Source-language frontends can also use `load_asm_source` to load each generated
source with its real companion files before linking. On the returned
`AsmProgram`, `namespace_local_symbols` qualifies private labels and aliases
without changing string data, `remove_source_externs` removes references resolved
by other units, and `append_link_unit` combines sections before final layout.
`build_asm_program` then runs the normal native assembly/link pipeline. These
source-program APIs are not relocatable-object or static-archive support.

### Relocatable objects and reusable C libraries

[The object module](src/r5asm/object_file.rs) uses native assembler encodings
and the `object` crate's ELF container reader/writer to emit genuine RV64 LP64D
`ET_REL` objects. It preserves sections/alignment, local versus public symbols,
PC-relative high/low pairs, calls/jumps/branches, and supported absolute data
relocations. Unsupported inputs are errors, not source-bundle fallbacks.

[The object linker](src/r5asm/object_linker.rs) applies relocations and reuses
the native ELF writer for executables. Static object links place initialized
writable data before aligned BSS in a single writable load segment. BSS and
its alignment padding are zero-filled by the loader rather than stored in
the ELF. When referenced without an input definition, `__bss_start` is the
first byte after initialized data, `_end` is the end of the writable image,
and `__global_pointer$` is `0x800` past the small data (`.sdata`/`.sbss`,
placed after other initialized data), or past the writable base without any.
This fixed layout does not implement GNU linker scripts.
Static links with explicit `_start` merge RV64 default-priority `.init_array`
entries in selected object and entry order and resolve `__init_array_start`
and `__init_array_end` to that table. Startup code must invoke the entries.
Constructor-table bounds without inputs (`__preinit_array_*`, `__init_array_*`,
`__fini_array_*`) resolve to an empty range, as with GNU linker scripts.
Priority-suffixed arrays and dynamic initialization are not supported.
Non-allocated `.gnu.warning.<symbol>` data is preserved in objects and
reported for referenced winning static definitions, not loaded by the guest.
[Static archives](src/r5asm/static_archive.rs) are deterministic standard `ar`
files with a GNU/SysV symbol index and dependency-driven member extraction.
The rescan API can also report each selected member's ordinal and the symbols
that caused its extraction.
[Dynamic linking](src/r5asm/shared_object.rs) emits PIC shared objects and
separate dynamic executables with eager GOT/PLT binding, public function/data
symbols, SONAME/NEEDED metadata, and standard loader relocations. Static/private
and hidden symbols are not exported; executable data definitions can interpose.

Both linkers accept GNU-built objects and archives for this profile, including
GCC's default PIE code and GNU Newlib/libgcc. `R_RISCV_ALIGN` padding is trimmed
to the required boundary, compressed branch and jump relocations are applied,
and label differences (`R_RISCV_ADD*`/`SUB*`, `R_RISCV_32_PCREL`) are computed.
A GOT load (`R_RISCV_GOT_HI20`) of a locally bound symbol becomes a direct
PC-relative address computation; preemptible symbols keep a dynamic GOT entry.
Hidden and internal definitions bind within the output. `.eh_frame` is dropped:
no unwind tables are registered or indexed.

The C CLI is in sibling `test_code_data/tooling/cbuild`. It exposes `-c`,
`--static-lib`, `--shared`, `--soname`, and `.o`/`.a`/`.so` input linking. These
paths preserve the current C backend's caller-owned frame/argument convention;
standard ELF containers alone do not certify another compiler's C ABI.
The initial supported object profile is little-endian RV64 LP64D. TLS, common
symbols, indirect-function resolvers, protected visibility, other relocation kinds
(reported by name), and dynamic address sequences outside the supported
compiler-emitted pairs are rejected.
Existing `.s`/`.rvsln` builds and their output conventions are unchanged.

The direct single-file build path remains available, and the project also exposes dedicated initialization entry points for INI-driven flows.

Example `project.ini`:

```ini
[asm]
main = boot.s
source = crt0.s, drivers.s, app.s, utils.s

[codegen]
replace_pseudo_code = true
generate_bin_and_code = false
build_target = 8

[linker]
virtual_address_start = 0x81000000
is_build_lib = false
enable_htif = false
soname = firmware
needed_libs = libxyz.so, libfoo.so
```

The relevant APIs are:

- `load_asm_solution_from_ini(ini_file_path)`
- `build_asm_solution_from_ini(ini_file_path)`
- `build_asm_from_ini(ini_file_path, output_file_name)`
- `build_asm(file_path, output_file_name, config)`

Relative paths are resolved from the INI file location, which makes it easy to assemble a project directory without manually flattening every source path.

When `is_build_lib = false`, output naming follows the executable flow (`<main>.elf`). When `is_build_lib = true`, the library emits a shared-object style result (`<main>.so`).

### Static section placement with a Markdown layout

Set `layout = firmware.layout.md` under `[linker]` in a `.rvsln` file. The
path is relative to the manifest. Do not also set `virtual_address_start`
(or its alias `start_address`). Leaving out `layout` preserves the existing
output. The layout applies to whole-program static RV32 and RV64 builds,
including HTIF. Dynamic executables, shared libraries, and native `.o` linking
do not use this format.

A layout document contains exactly one top-level `r5ld-v1` fence. Write
explanatory Markdown outside the fence; only its INI-style records are
linker input. For example:

````markdown
# Firmware layout

Leave room at the start of the code region for the boot environment.

```r5ld-v1
[layout]
entry = boot

[region.CODE]
origin = 0x81000000
length = 0x00100000

[region.RAM]
origin = 0x82000000
length = 0x00100000

[section.text]
region = CODE
address = 0x81004000
align = 0x2000

[section.rodata]
region = CODE

[section.data]
region = RAM

[section.bss]
region = RAM
```
````

Numbers are decimal or `0x` hexadecimal; `align` is in bytes. Map `.text`
and every other section class used by the program. Regions must not overlap.
Rules in a region are placed in declaration order, from low to high addresses.
With no `address`, a rule starts at the next aligned address. The default
alignment is 4 KiB; a larger power of two can align a section's memory address
without increasing file padding. An explicit `address` must satisfy the
alignment and region bounds exactly. Empty sections emit no load segment.
Blank lines and full-line `#` and `;` comments are allowed inside the fence.

`entry` names a label in executable text. Without it, the linker looks for
`_start` and then `main`. Permissions stay derived from section type: RX text,
R rodata, RW data and BSS. BSS reserves zero-initialized memory without file
payload. The ELF records one memory address per segment (`p_paddr = p_vaddr`);
file offsets are assigned independently. PC-relative references must still
fit the RISC-V instruction or relocation that encodes them. Inspect the
resolved segments with `readelf -h -l` or in the existing `linker.md` report
artifact. For RV32, the artifact and the `asm-linker.md` trace snapshot show
the serialized ELF32 header and program headers.

This is not GNU `.ld` syntax. V1 does not support separate load addresses,
input-section wildcards, expression-defined symbols, or custom program headers.

### Compilation reporting and checked writes

`build_asm_with_reporter`, `build_asm_solution_with_reporter`, and
`build_asm_solution_to_file_with_reporter` accept the original arguments followed
by `&core_utils::diagnostics::Reporter`. Existing entrypoints remain usable.
Events distinguish `asm.read`, `asm.parse`, `asm.rounds.second`,
`asm.rounds.third`, and `asm.link`, including failed stages. Errors retain input
and output paths and available underlying causes; the owning frontend publishes
the diagnostic once and finishes its `CompilationSession`.

Use `ASMSolution::try_save_to_disk(&mut self, path: &str) -> Result<(), AsmError>`
for checked source/data writes with unchanged paths and serialization.
`save_to_disk` retains its original `()` signature and panic-on-failure behavior.
When a reporter is entered, checked saves emit `asm.write_solution` stage
events. Merged-source debug snapshots are opt-in through
`ReportingOptions::trace`, as do linker Markdown snapshots; the no-reporter
build retains its legacy `temp.s` and `linker_debug.md` output. Explicitly
requested assembly listings also propagate write failures.
`AsmError::is_io_error()` classifies legacy and contextual I/O failures;
`io_context()` returns optional `(operation, path, cause)` strings. Build wrappers
preserve that typed context instead of flattening I/O failures into general errors.

---

## Markdown and structured data sections

`read_data_md()` and the surrounding data-loader helpers let you generate `.data` blocks from Markdown tables, instead of hand-writing raw binary layouts.

Example markdown:

```markdown
| label   | type | value |
|---------|------|-------|
| msg_len | word | 13    |
| msg_ptr | word | 0     |
```

This can be stored next to the `.s` file as a matching `.data.md` entry and merged into the assembled program automatically.

This is useful for keeping tables, constants, and payload data close to the code that uses them.

Mermaid `packet` diagrams in `<source>.data/` expose byte offsets as `PacketName_field`
constants without allocating data. For example, `li t0, Header_length` loads the byte
offset of the `length` field in a packet titled `Header`.

---

## Mermaid state-machine generation

The assembler includes a Mermaid code-generation path for finite-state machine logic.

Example diagram:

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Running: start
    Running --> Idle: stop
    Running --> Fault: error
    Fault --> Idle: reset
```

The generator can emit:

- `EVENT_*` constants
- `STATE_*` constants
- a `.data` jump table
- a `.text` dispatcher that dispatches based on the current state and incoming event

This is designed to help turn visual workflow/state diagrams into assembly logic without hand-writing a large nested control-flow structure.

---

## Supported instruction families

This assembler has broad scalar and selected vector extension coverage. The
instruction surface is defined by `src/r5asm/r5asm.pest`, the scalar opcode and
metadata tables, and the specialized emitters in `src/r5asm/*_instructions.rs`
and `src/r5asm/vector_incs/vector_emitter.rs`. The current source-backed
families include:

- **I / E** — RV32/RV64 base integer encodings and the reduced-register `E`
  execution path, including arithmetic, logic, shifts, branches, loads/stores,
  `jal`/`jalr`, fences, `ecall`, and `ebreak`
- **RVC** — compressed 16-bit instructions in the project-supported subset
- **M** — multiply/divide/remainder operations, including `mul`, `div`, `rem`, and RV64 word variants such as `mulw`, `divw`, and `remw`
- **A / Zaamo / Zalrsc** — load-reserved/store-conditional and the RV32/RV64
  atomic memory-operation encodings
- **Zba** — address-generation instructions such as `sh1add`, `sh2add`, `sh3add`, `add.uw`, `sh1add.uw`, `sh2add.uw`, `sh3add.uw`, and `slli.uw`
- **Zbb** — basic bit-manip operations including `andn`, `orn`, `xnor`, `rol`, `ror`, `rori`, `clz`, `ctz`, `cpop`, `sext.b`, `sext.h`, `orc.b`, `rev8`, `zext.h`, `min`, `minu`, `max`, `maxu`, and RV64 word forms such as `clzw`, `ctzw`, `cpopw`, `rolw`, `rorw`, and `roriw`
- **Zbc** — carryless multiply operations in the supported subset
- **Zbs** — single-bit operations such as `bclr`, `bext`, `binv`, `bset`, and their immediate forms (`bclri`, `bexti`, `binvi`, `bseti`)
- **Zbkb / Zbkx** — scalar cryptographic bit operations such as `pack`, `packh`, `packw`, `xperm4`, and `xperm8`
- **Zc** — `Zca`, `Zcb`, `Zcd`, `Zcf`, `Zclsd`, `Zcmop`, `Zcmp`, and `Zcmt`
  parsing and emission; `Zce` is represented as the applicable composition
- **Zicond** — `czero.eqz` and `czero.nez`
- **XTheadBb 1.0** — `th.rev rd, rs1` reverses all XLEN bytes on RV32 and
  RV64. It requires a whole-file `.option arch, +xtheadbb` before the first
  section. The directive does not enable the extension on the target CPU.
- **K crypto** — RV32 and RV64 AES forms, SHA-256/SHA-512, SM3, SM4, and the
  `Zbkb`/`Zbkc`/`Zbkx` scalar building blocks; `Zkr` and `Zkt` are treated as
  CSR/timing properties rather than extra arithmetic opcodes
- **F / D** — single- and double-precision floating-point instructions including loads/stores, arithmetic, comparisons, class, conversion, and fused multiply-add forms
- **Q** — quad-precision loads/stores, arithmetic, conversions, comparisons,
  classification, and fused operations
- **Zfh / Zfhmin / Zfbfmin / Zfa** — half-precision and additional
  floating-point operations, including bfloat16 conversions
- **Atomics and memory/system additions** — `Zabha`, `Zacas`, `Zalasr`,
  `Zawrs`, `Zilsd`, `Zicbom`, `Zicbop`, `Zicboz`, and the complete TSO fence
  encoding exposed by `Ztso`
- **Hints / CFI** — `Zihintpause`, `Zihintntl`, `Zimop`, `Zicfilp`, and
  `Zicfiss`
- **RVV / V** — setup, integer/fixed-point/floating-point arithmetic,
  widening/narrowing, reductions, masks, permutation, gather/slide/compress,
  cryptographic/vector adjunct forms, and unit/strided/indexed/segmented
  load-store families. Memory spellings are pattern-generated rather than
  enumerated in `instruction_register.csv`.
- **CSR / privileged / hypervisor** — all six `Zicsr` instructions,
  `Zifencei`, base trap/return helpers, Svinval, Smrnmi, Ssctr, and the H
  hypervisor loads/stores/fences
- **Pseudo-instructions** — expanded during the second-round assembler pass

The 2026-12-27 workspace audit is recorded in
`CLR/test_code_data/documents/riscv_missing_instructions/`. Counts and status
must be read per source layer: `opcode.csv` is the scalar table,
`instruction_register.csv` is metadata, and the vector and specialized emitters
are additional implementation evidence. Recognizing an extension in
`code_option/extension.rs` alone does not prove instruction implementation.

### Compact optimization

The existing `r5asm::OPTIMIZE_TO_COMPACT_CODE` flag is opt-in and remains
disabled by default. Set it before starting assembly, not concurrently with
other builds. The pass checks RV32/RV64 operand legality and preserves byte
offsets; unsupported compaction targets and relocation/symbolic control
transfers are not silently substituted. The broader Zc parser/emitter is
not synonymous with the compact optimizer's accepted substitution set.
Relocatable objects are compressed under the same opt-in, using
`R_RISCV_RVC_BRANCH`/`RVC_JUMP` for relocated branches; `call`/`tail` pairs stay
four-byte instructions for the linker. `.option norvc` keeps the following
instructions uncompressed, restored by `.option push`/`pop`.

See the [coverage audit and human-review missing-entry list](doc/compact-optimization-audit.md)
for the metadata contract, limitations and validation boundaries. The public
`Instruction::convert_to_compact_for_target` and
`AsmProgram::get_machine_code_list_for_target` helpers accept build target
4 (RV32) or 8 (RV64); their original no-target helpers retain the RV64 default.

`cargo test --lib --test compact_dynamic compact_ -- --test-threads=1`
runs the focused host and fixed-PLT regressions. The
`compact_native` example assembles the reviewed RV64 sources through this
library into a new ELF without overwriting existing output:

```powershell
New-Item -ItemType Directory -Path .\target\compact-native -Force | Out-Null
cargo run --example compact_native -- ..\test_code_data\test_r5asm\compact_native.s target\compact-native\compact-on.elf on
```

Execute the ELF separately in QEMU and require guest exit 42 or 142. The
general fixture also supports `off`; `compact_native_offsets.s` is a separate
optimized-only literal-displacement fixture, and the example refuses `off`
for that input. Both assembly fixtures belong to the separate
[test_code_data repository](https://github.com/NomoLynx/test_code_data/tree/main/test_r5asm);
their byte-preserving move is in
[NomoLynx/test_code_data#20](https://github.com/NomoLynx/test_code_data/pull/20).
The command assumes sibling checkouts. Fixed numeric control-flow spans and
assembler-generated PLT instruction widths are preserved during compaction.
The current upstream ELF writer
is ELF64-only, so RV32 encoding checks are not RV32 runtime acceptance.

### Floating-point data directives

- `.float` and `.double` directives emit floating-point literals even when a
  label has the same spelling (for example, `NaN`). Integer address operands
  such as `.dword NaN` still resolve the label.
- Signed infinities such as `inf` and `-inf` retain their IEEE-754 representation.
  Invalid floating operands produce an assembly diagnostic.
- Floating-point pseudo helpers such as `pushf32` / `popf32` and `pushf64` / `popf64` are available.

> Note: Source support is broad, but extension-option recognition is not the
> same as complete runtime validation. In particular, `Sdext` still lacks
> `dret`, and vector/privileged adjunct extensions that add no distinct scalar
> mnemonic require extension-specific acceptance and metadata review.

---

## Public API overview

### `parse_asm_use_default_config(input)`

Parses text with the default configuration and performs the follow-on second/third-round assembly passes needed by the built-in project flow.

### `parse_asm(input, config)`

Parses assembly text with a caller-supplied `CodeGenConfiguration`, which controls pseudo-op expansion, binary generation, linker parameters, and macro behavior.

### `build_asm_snippet(input, parameters)`

Builds a `.text`-only instruction snippet and returns its machine-code bytes. `BuildSnippetParameters`
can supply a starting PC and label/value parameters for embedding into generated code.

### `CodeGenConfiguration`

Main configuration object for the assembly pipeline.

### `AsmProgram`

The parsed assembly program model; it tracks sections, labels, relocations, and the later ELF emission path.

### `LinkerConfig`

Controls ELF output such as virtual address layout, opt-in bare-metal HTIF symbol synthesis (`enable_htif`), symbol-table stripping (`strip_symbols`), shared-library mode, `SONAME`, and dynamic `DT_NEEDED` entries.

Static executables carry section headers (`.text`, `.rodata`, `.data`, `.bss`) and `.symtab`/`.strtab`, so `nm`, `objdump -d` and simulators can resolve symbols. Function sizes come from `.size` directives. Set `strip_symbols = true` under `[linker]` to omit them from directly built executables; HTIF programs keep theirs. When linking objects, `object_linker::link_objects_stripped` removes every symbol, including `tohost`/`fromhost`, like `ld -s`.

When `enable_htif` (or `htif` in `[linker]`) is set to `true`:
- Missing `tohost` and `fromhost` 8-byte zero-initialized objects are automatically appended to `.data` with 64-byte alignment (existing `.data` definitions are preserved without duplication).
- Executables stay on the static `ET_EXEC` path even when `.globl` directives are present, and emit static `.symtab`, `.strtab`, and `.shstrtab` section headers for both RV64 (`ELF64`) and RV32 (`ELF32`) simulators (such as Spike and QEMU bare-metal machines).

HTIF programs can end with the `htif_exit` macro:

```asm
    htif_exit 42        # immediate exit code, -2048 to 2047
    htif_exit a0        # exit code held in a register
```

Both forms write `tohost` with two 32-bit stores (QEMU acts on the upper word), so the same sequence works on RV32 and RV64. They clobber `t0` and `t1` and need a `tohost` symbol, which HTIF linking provides. Run the ELF with Spike (`--isa` matching the XLEN) or `qemu-system-riscv{32,64} -machine spike -nographic -bios program.elf`. QEMU 10.2.0 starts at the ELF entry point; QEMU 8.2.2 jumps to `0x80000000` instead and never reaches the program.

---

## Optimization flags

Code generation optimizations are controlled per build through `CodeGenConfiguration`:

```rust
let mut config = riscv_asm_lib::r5asm::code_gen_config::CodeGenConfiguration::default();
config.set_optimize_to_compact_code(true);
```

`OPTIMIZE_CODE_GEN` and `OPTIMIZE_TO_COMPACT_CODE` still exist for process-wide defaults.
When set before creating `CodeGenConfiguration`, they seed the initial config values.

---

## Data files and templates

The crate includes a few generated or template assets used by the assembler:

| File | Purpose |
|---|---|
| `src/r5asm/opcode/opcode.csv` | RISC-V opcode encoding table |
| `src/r5asm/opcode/opcode_col.csv` | Opcode column metadata |
| `src/r5asm/r5inc.mermaid` | Mermaid definition for the `R5Inc` data model |
| `src/data/dynamic_plt0.s` | PLT stub template for dynamic linking |
| `src/data/dynamic_pltn.s` | Additional PLT stub template for dynamic linking |
| `src/templates/state_machine.template` | State-machine assembly template |
| `src/templates/state_machine_event.template` | Event-driven state-machine template |

---

## License

See the repository root for license information.
