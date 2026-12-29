# AIL Native Rust Compiler (`ailc-rs`) Zero-Cargo Windows PowerShell Builder
# Mirrors `ailc-rs/build.sh` 1:1 with zero external crates and zero `cargo`.
$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
Push-Location $ScriptDir
try {
    if (-not (Test-Path "target")) {
        New-Item -ItemType Directory -Path "target" | Out-Null
    }

    $Flags = @("--edition", "2021", "-C", "opt-level=3", "-C", "codegen-units=1")

    function Invoke-Rustc {
        param([string[]]$ArgsList)
        & rustc @ArgsList
        if ($LASTEXITCODE -ne 0) {
            throw "rustc failed with exit code $LASTEXITCODE"
        }
    }

    Invoke-Rustc ($Flags + @("--crate-type=lib", "--crate-name=ailc_lexer", "ailc-lexer/src/lib.rs", "-o", "target/libailc_lexer.rlib"))
    Invoke-Rustc ($Flags + @("--crate-type=lib", "--crate-name=ailc_parser", "-L", "dependency=target", "--extern", "ailc_lexer=target/libailc_lexer.rlib", "ailc-parser/src/lib.rs", "-o", "target/libailc_parser.rlib"))
    Invoke-Rustc ($Flags + @("--crate-type=lib", "--crate-name=ailc_hir", "-L", "dependency=target", "--extern", "ailc_lexer=target/libailc_lexer.rlib", "--extern", "ailc_parser=target/libailc_parser.rlib", "ailc-hir/src/lib.rs", "-o", "target/libailc_hir.rlib"))
    Invoke-Rustc ($Flags + @("--crate-type=lib", "--crate-name=ailc_typeck", "-L", "dependency=target", "--extern", "ailc_parser=target/libailc_parser.rlib", "ailc-typeck/src/lib.rs", "-o", "target/libailc_typeck.rlib"))
    Invoke-Rustc ($Flags + @("--crate-type=lib", "--crate-name=ailc_borrow", "-L", "dependency=target", "--extern", "ailc_lexer=target/libailc_lexer.rlib", "--extern", "ailc_parser=target/libailc_parser.rlib", "--extern", "ailc_typeck=target/libailc_typeck.rlib", "ailc-borrow/src/lib.rs", "-o", "target/libailc_borrow.rlib"))
    Invoke-Rustc ($Flags + @("--crate-type=lib", "--crate-name=ailc_codegen", "-L", "dependency=target", "--extern", "ailc_lexer=target/libailc_lexer.rlib", "--extern", "ailc_parser=target/libailc_parser.rlib", "--extern", "ailc_hir=target/libailc_hir.rlib", "ailc-codegen/src/lib.rs", "-o", "target/libailc_codegen.rlib"))
    Invoke-Rustc ($Flags + @("--crate-type=lib", "--crate-name=ailc_pkg", "-L", "dependency=target", "--extern", "ailc_hir=target/libailc_hir.rlib", "ailc-pkg/src/lib.rs", "-o", "target/libailc_pkg.rlib"))
    Invoke-Rustc ($Flags + @("--crate-type=lib", "--crate-name=ailc_tools", "-L", "dependency=target", "--extern", "ailc_lexer=target/libailc_lexer.rlib", "--extern", "ailc_parser=target/libailc_parser.rlib", "ailc-tools/src/lib.rs", "-o", "target/libailc_tools.rlib"))
    Invoke-Rustc ($Flags + @("--crate-type=lib", "--crate-name=ailc_mcp", "-L", "dependency=target", "--extern", "ailc_lexer=target/libailc_lexer.rlib", "--extern", "ailc_parser=target/libailc_parser.rlib", "--extern", "ailc_hir=target/libailc_hir.rlib", "--extern", "ailc_typeck=target/libailc_typeck.rlib", "--extern", "ailc_borrow=target/libailc_borrow.rlib", "--extern", "ailc_codegen=target/libailc_codegen.rlib", "--extern", "ailc_pkg=target/libailc_pkg.rlib", "--extern", "ailc_tools=target/libailc_tools.rlib", "ailc-mcp/src/lib.rs", "-o", "target/libailc_mcp.rlib"))
    Invoke-Rustc ($Flags + @("--crate-type=lib", "--crate-name=ailc_lsp", "-L", "dependency=target", "--extern", "ailc_lexer=target/libailc_lexer.rlib", "--extern", "ailc_parser=target/libailc_parser.rlib", "--extern", "ailc_hir=target/libailc_hir.rlib", "--extern", "ailc_typeck=target/libailc_typeck.rlib", "--extern", "ailc_borrow=target/libailc_borrow.rlib", "--extern", "ailc_mcp=target/libailc_mcp.rlib", "--extern", "ailc_tools=target/libailc_tools.rlib", "ailc-lsp/src/lib.rs", "-o", "target/libailc_lsp.rlib"))
    Invoke-Rustc ($Flags + @("-C", "strip=symbols", "--crate-type=bin", "-L", "dependency=target", "--extern", "ailc_lexer=target/libailc_lexer.rlib", "--extern", "ailc_parser=target/libailc_parser.rlib", "--extern", "ailc_hir=target/libailc_hir.rlib", "--extern", "ailc_typeck=target/libailc_typeck.rlib", "--extern", "ailc_borrow=target/libailc_borrow.rlib", "--extern", "ailc_codegen=target/libailc_codegen.rlib", "--extern", "ailc_pkg=target/libailc_pkg.rlib", "--extern", "ailc_mcp=target/libailc_mcp.rlib", "--extern", "ailc_lsp=target/libailc_lsp.rlib", "--extern", "ailc_tools=target/libailc_tools.rlib", "ailc-cli/src/main.rs", "-o", "target/ailc-rs.exe"))

    $Bytes = (Get-Item "target/ailc-rs.exe").Length
    Write-Host "Built ailc-rs/target/ailc-rs.exe ($Bytes bytes)"
} finally {
    Pop-Location
}
