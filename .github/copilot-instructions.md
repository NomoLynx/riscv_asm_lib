# Copilot Repository Instructions (`NomoLynx/riscv_asm_lib`)

## 1. Mandatory Pre-PR Local Build & Full Test Suite Gate

Because cross-repo GitHub Actions E2E CI triggers **post-merge on `main`**, **every pull request prepared for review or merge must first run a local build and execute all current host unit tests plus all C and assembly QEMU test cases** — never rely solely on `cargo test --lib` or a few targeted `.s` fixtures.

### Required Sibling Workspace
Build and validate in a clean sibling layout (preserving any uncommitted work in active local checkouts):
- `clang`, `CLR`, `riscv_asm_lib`, `test_code_data`, `core_utils`, `parser_lib`, `rust_macro`, `rust_macro_internal`, `build_utils`

### Required Pre-PR Verification Commands
1. **Assembler Unit & Integration Tests:**
   ```powershell
   cargo test --locked --test compact_dynamic
   ```
2. **Full End-to-End Build + QEMU Suite (`gate.ps1`):** commit your changes first. The gate runs `run_qemu.ps1 -Mode all` in a shared workspace and build cache, waits for other gate runs, and tests your committed `HEAD` (see the `test_code_data` instructions).
   - **Windows (`pwsh` / PowerShell + WSL Ubuntu QEMU):**
     ```powershell
     pwsh -NoProfile -File ..\test_code_data\tooling\qemu_exe\gate.ps1 -WslDistro Ubuntu
     ```
   - **Linux (`pwsh` + native QEMU):**
     ```bash
     pwsh -NoProfile -File ../test_code_data/tooling/qemu_exe/gate.ps1
     ```
3. **Compact (`C` / `Zc`) Pass Changes (when touching `asm_program.rs`, `instruction.rs`, or `zc_instructions.rs`):**
   Also verify `examples/compact_native.rs` end-to-end in QEMU (`exit 42`) for `compact_native.s` (`on` and `off`) and `compact_native_offsets.s` (`on`).

A PR is ready for review/merge only when the full suite exits `0` with **`0` unexpected regressions** across all Rust unit tests, RV32/RV64 assembly suites, `.rvsln` solutions, and `clang/*.c` programs.

## 2. Assembler Engineering Guardrails

- **Acceptance Exit Codes**: Native RISC-V test ELFs pass **only** on observed QEMU guest exit code **`42` or `142`**.
- **Cross-Platform Path Handling**: Normalize both `/` and `\` separators when resolving `.rvsln` manifests and `foo.data.md` / `foo.data/` companion inputs so Windows and Linux builds behave identically.
- **Fixed-Width vs Compact Sections**: Preserve uncompressed 32-bit encodings in fixed-entry sections such as PLT stubs (`second_round_with_compact(..., false)`), and re-resolve label-backed branch offsets after any instruction width compaction.
- **Clean Commits**: Never commit generated `.elf` / `.so` binaries, `logs/app.log`, `linker_debug.md`, `temp.s`, or Cargo `target/` outputs.

## 3. Pull Request Description Format

- **Always Target `main` & Avoid Companion Auto-Close Keywords**:
  - Open every pull request directly against `--base main` (never target an already-merged branch, and avoid stacking onto unmerged feature branches whenever changes can be based on `main`).
  - Never write GitHub auto-closing phrases (`fix NomoLynx/...#<N>`, `closes #<N>`, `resolves #<N>`) when referencing a companion PR that still needs to be merged; write `companion PR \`NomoLynx/...#<N>\`` instead.

Every PR description must include:
1. **Summary & Issues Resolved**: Clear explanation of the problem, failure symptoms, and root causes being resolved.
2. **Key Changes (with Associated Changed Files)**: Numbered key changes listing the exact changed file paths in each heading (for example, `1. **Short Title (`src/r5asm/file1.rs`, `src/r5asm/file2.rs`)**`), plus an **Associated Changed Files** mapping table when multiple files are modified.
3. **Validation**: Exact local crate unit-test and full-suite (`gate.ps1`) QEMU verification results (`Pass` / `Known Baseline` / `0` regressions).
