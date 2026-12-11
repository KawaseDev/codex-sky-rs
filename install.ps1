<#
.SYNOPSIS
  Zero-config installer for sky-computer-use-rs on Windows (downloads prebuilt release binaries
  or builds from source, installs skills, and registers MCP configs across all harnesses).

.EXAMPLE
  irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1 | iex
  & ([scriptblock]::Create((irm https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.ps1))) -All
  .\install.ps1 -Antigravity -Codex -ClaudeCode -Cursor
  .\install.ps1 -Uninstall
#>

[CmdletBinding()]
param(
    [switch]$All,
    [switch]$BinariesOnly,
    [switch]$FromSource,
    [switch]$Uninstall,
    [string]$Version = "latest",
    [switch]$Antigravity,
    [switch]$Codex,
    [switch]$ClaudeCode,
    [switch]$ClaudeDesktop,
    [switch]$Cursor,
    [switch]$Windsurf,
    [switch]$OpenCode,
    [switch]$Gemini,
    [switch]$Zed,
    [switch]$VSCode
)

$ErrorActionPreference = "Stop"

$RepoSlug = "KawaseDev/sky-computer-use-rs"
$RawBase = "https://raw.githubusercontent.com/$RepoSlug/main"
$BinDir = Join-Path $env:LOCALAPPDATA "codex-sky\bin"
$SkillDir = Join-Path $HOME ".agents\skills\codex-sky"
$TargetTriple = "x86_64-pc-windows-msvc"

function Set-JsonMcpEntry {
    param(
        [string]$Path,
        [string]$RootKey,
        [hashtable]$Entry,
        [bool]$OnlyIfParentExists
    )
    $parent = Split-Path -Parent $Path
    if ($OnlyIfParentExists -and -not (Test-Path $parent) -and -not (Test-Path $Path)) {
        return $false
    }
    if (-not (Test-Path $parent)) { New-Item -ItemType Directory -Path $parent -Force | Out-Null }
    $data = @{}
    if (Test-Path $Path) {
        try {
            $parsed = Get-Content -Raw -Encoding UTF8 $Path | ConvertFrom-Json -AsHashtable
            if ($parsed -is [hashtable]) { $data = $parsed }
        } catch {
            $data = @{}
        }
    }
    if (-not $data.ContainsKey($RootKey) -or -not ($data[$RootKey] -is [hashtable])) {
        $data[$RootKey] = @{}
    }
    $data[$RootKey]["codex-sky"] = $Entry
    ($data | ConvertTo-Json -Depth 12) + "`n" | Set-Content -Encoding UTF8 -NoNewline $Path
    return $true
}

function Remove-JsonMcpEntry {
    param([string]$Path, [string]$RootKey)
    if (-not (Test-Path $Path)) { return }
    try {
        $data = Get-Content -Raw -Encoding UTF8 $Path | ConvertFrom-Json -AsHashtable
        if ($data -is [hashtable] -and $data.ContainsKey($RootKey) -and $data[$RootKey].ContainsKey("codex-sky")) {
            $data[$RootKey].Remove("codex-sky")
            ($data | ConvertTo-Json -Depth 12) + "`n" | Set-Content -Encoding UTF8 -NoNewline $Path
            Write-Host "  - removed codex-sky from $Path"
        }
    } catch {}
}

if ($Uninstall) {
    Write-Host "[sky-computer-use-rs] uninstalling binaries, skills, and MCP entries..."
    Remove-Item -Force -ErrorAction SilentlyContinue `
        (Join-Path $BinDir "sky_windows.exe"), `
        (Join-Path $BinDir "node_repl.exe"), `
        (Join-Path $BinDir "cua_repl.exe")
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue `
        $SkillDir, `
        (Join-Path $HOME ".gemini\config\skills\codex-sky"), `
        (Join-Path $HOME ".claude\skills\codex-sky"), `
        (Join-Path $HOME ".codex\skills\codex-sky")

    Remove-JsonMcpEntry (Join-Path $HOME ".gemini\config\mcp_config.json") "mcpServers"
    Remove-JsonMcpEntry (Join-Path $HOME ".claude.json") "mcpServers"
    Remove-JsonMcpEntry (Join-Path $env:APPDATA "Claude\claude_desktop_config.json") "mcpServers"
    Remove-JsonMcpEntry (Join-Path $HOME ".cursor\mcp.json") "mcpServers"
    Remove-JsonMcpEntry (Join-Path $HOME ".codeium\windsurf\mcp_config.json") "mcpServers"
    Remove-JsonMcpEntry (Join-Path $HOME ".config\opencode\opencode.json") "mcp"
    Remove-JsonMcpEntry (Join-Path $HOME ".gemini\settings.json") "mcpServers"
    Remove-JsonMcpEntry (Join-Path $env:APPDATA "Zed\settings.json") "context_servers"
    Remove-JsonMcpEntry (Join-Path $env:APPDATA "Code\User\mcp.json") "servers"

    $codexToml = Join-Path $HOME ".codex\config.toml"
    if (Test-Path $codexToml) {
        $txt = Get-Content -Raw -Encoding UTF8 $codexToml
        $updated = [regex]::Replace($txt, '(?ms)\r?\n?^\[mcp_servers\.codex-sky\].*?(?=^\[(?!(?:mcp_servers\.codex-sky\b))|\Z)', '')
        if ($updated -ne $txt) {
            ($updated.TrimEnd() + "`n") | Set-Content -Encoding UTF8 -NoNewline $codexToml
            Write-Host "  - removed codex-sky from $codexToml"
        }
    }
    Write-Host "[sky-computer-use-rs] uninstalled cleanly."
    exit 0
}

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("codex-sky-install-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TempDir -Force | Out-Null

try {
    New-Item -ItemType Directory -Path $BinDir -Force | Out-Null
    $SkillSrc = $null

    $LocalRepo = if ($PSScriptRoot -and (Test-Path (Join-Path $PSScriptRoot "Cargo.toml"))) { $PSScriptRoot } else { $null }

    if ($FromSource -or ($LocalRepo -and $Version -eq "latest")) {
        $SrcDir = $LocalRepo
        if (-not $SrcDir) {
            $SrcDir = Join-Path $TempDir "src"
            Write-Host "[sky-computer-use-rs] cloning $RepoSlug..."
            git clone --depth 1 "https://github.com/$RepoSlug.git" $SrcDir
        }
        Write-Host "[sky-computer-use-rs] building release binaries with cargo..."
        cargo build --release --manifest-path (Join-Path $SrcDir "Cargo.toml") -p sky-windows -p node-repl -p cua-repl
        foreach ($bin in @("sky_windows.exe", "node_repl.exe", "cua_repl.exe")) {
            Copy-Item -Force (Join-Path $SrcDir "target\release\$bin") (Join-Path $BinDir $bin)
        }
        $SkillSrc = Join-Path $SrcDir "skills\codex-sky\SKILL.md"
    } else {
        $Asset = "sky-computer-use-rs-$TargetTriple.zip"
        $Url = if ($Version -eq "latest") {
            "https://github.com/$RepoSlug/releases/latest/download/$Asset"
        } else {
            "https://github.com/$RepoSlug/releases/download/$Version/$Asset"
        }
        $ZipPath = Join-Path $TempDir $Asset
        $ExtractDir = Join-Path $TempDir "extract"
        Write-Host "[sky-computer-use-rs] downloading prebuilt release from $Url..."
        try {
            Invoke-WebRequest -Uri $Url -OutFile $ZipPath -UseBasicParsing
            Expand-Archive -Path $ZipPath -DestinationPath $ExtractDir -Force
            foreach ($bin in @("sky_windows.exe", "node_repl.exe", "cua_repl.exe")) {
                Copy-Item -Force (Join-Path $ExtractDir $bin) (Join-Path $BinDir $bin)
            }
            if (Test-Path (Join-Path $ExtractDir "SKILL.md")) {
                $SkillSrc = Join-Path $ExtractDir "SKILL.md"
            } elseif (Test-Path (Join-Path $ExtractDir "skills\codex-sky\SKILL.md")) {
                $SkillSrc = Join-Path $ExtractDir "skills\codex-sky\SKILL.md"
            }
        } catch {
            Write-Host "[sky-computer-use-rs] prebuilt archive unavailable; falling back to cargo source build..."
            $SrcDir = Join-Path $TempDir "src"
            git clone --depth 1 "https://github.com/$RepoSlug.git" $SrcDir
            cargo build --release --manifest-path (Join-Path $SrcDir "Cargo.toml") -p sky-windows -p node-repl -p cua-repl
            foreach ($bin in @("sky_windows.exe", "node_repl.exe", "cua_repl.exe")) {
                Copy-Item -Force (Join-Path $SrcDir "target\release\$bin") (Join-Path $BinDir $bin)
            }
            $SkillSrc = Join-Path $SrcDir "skills\codex-sky\SKILL.md"
        }
    }

    if (-not $SkillSrc -or -not (Test-Path $SkillSrc)) {
        $SkillSrc = Join-Path $TempDir "SKILL.md"
        Invoke-WebRequest -Uri "$RawBase/skills/codex-sky/SKILL.md" -OutFile $SkillSrc -UseBasicParsing
    }

    New-Item -ItemType Directory -Path $SkillDir -Force | Out-Null
    Copy-Item -Force $SkillSrc (Join-Path $SkillDir "SKILL.md")

    $GeminiSkillDir = Join-Path $HOME ".gemini\config\skills\codex-sky"
    New-Item -ItemType Directory -Path $GeminiSkillDir -Force | Out-Null
    Copy-Item -Force $SkillSrc (Join-Path $GeminiSkillDir "SKILL.md")

    if ($BinariesOnly) {
        Write-Host "[sky-computer-use-rs] installed binaries into $BinDir and skill into $SkillDir."
        exit 0
    }

    $Explicit = @()
    if ($Antigravity)   { $Explicit += "antigravity" }
    if ($Codex)         { $Explicit += "codex" }
    if ($ClaudeCode)    { $Explicit += "claude-code" }
    if ($ClaudeDesktop) { $Explicit += "claude-desktop" }
    if ($Cursor)        { $Explicit += "cursor" }
    if ($Windsurf)      { $Explicit += "windsurf" }
    if ($OpenCode)      { $Explicit += "opencode" }
    if ($Gemini)        { $Explicit += "gemini" }
    if ($Zed)           { $Explicit += "zed" }
    if ($VSCode)        { $Explicit += "vscode" }

    $OnlyExisting = $false
    if ($All -or $Explicit.Count -eq 0) {
        $OnlyExisting = $true
        $Explicit = @("antigravity", "codex", "claude-code", "claude-desktop", "cursor", "windsurf", "opencode", "gemini", "zed", "vscode")
    }

    $CuaCmd = Join-Path $BinDir "cua_repl.exe"
    $NodeReplPath = Join-Path $BinDir "node_repl.exe"
    $SkyWinPath = Join-Path $BinDir "sky_windows.exe"
    $EnvBlock = @{
        "CUA_REPL_ENABLED_SURFACES" = "computer"
        "CUA_REPL_NODE_REPL_PATH"   = $NodeReplPath
        "OAI_SKY_WINDOWS_BIN"       = $SkyWinPath
    }

    $Configured = @()
    foreach ($h in $Explicit) {
        switch ($h) {
            "antigravity" {
                $p = Join-Path $HOME ".gemini\config\mcp_config.json"
                if (Set-JsonMcpEntry $p "mcpServers" @{ command = $CuaCmd; args = @(); disabled = $false; env = $EnvBlock } $OnlyExisting) {
                    $Configured += "antigravity ($p)"
                }
            }
            "codex" {
                $p = Join-Path $HOME ".codex\config.toml"
                $parent = Split-Path -Parent $p
                if (-not $OnlyExisting -or (Test-Path $parent) -or (Test-Path $p)) {
                    if (-not (Test-Path $parent)) { New-Item -ItemType Directory -Path $parent -Force | Out-Null }
                    $txt = if (Test-Path $p) { Get-Content -Raw -Encoding UTF8 $p } else { "" }
                    $cuaEsc = $CuaCmd.Replace("\", "\\")
                    $nrEsc = $NodeReplPath.Replace("\", "\\")
                    $swEsc = $SkyWinPath.Replace("\", "\\")
                    $block = "[mcp_servers.codex-sky]`ncommand = `"$cuaEsc`"`nargs = []`nstartup_timeout_sec = 120`n`n[mcp_servers.codex-sky.env]`nCUA_REPL_ENABLED_SURFACES = `"computer`"`nCUA_REPL_NODE_REPL_PATH = `"$nrEsc`"`nOAI_SKY_WINDOWS_BIN = `"$swEsc`"`n"
                    $pat = '(?ms)^\[mcp_servers\.codex-sky\].*?(?=^\[(?!(?:mcp_servers\.codex-sky\b))|\Z)'
                    if ([regex]::IsMatch($txt, $pat)) {
                        $txt = [regex]::Replace($txt, $pat, $block + "`n")
                    } else {
                        if ($txt -and -not $txt.EndsWith("`n")) { $txt += "`n" }
                        if ($txt) { $txt += "`n" }
                        $txt += $block
                    }
                    $txt | Set-Content -Encoding UTF8 -NoNewline $p
                    $skDir = Join-Path $HOME ".codex\skills\codex-sky"
                    New-Item -ItemType Directory -Path $skDir -Force | Out-Null
                    Copy-Item -Force $SkillSrc (Join-Path $skDir "SKILL.md")
                    $Configured += "codex ($p)"
                }
            }
            "claude-code" {
                $p = Join-Path $HOME ".claude.json"
                if (Set-JsonMcpEntry $p "mcpServers" @{ type = "stdio"; command = $CuaCmd; args = @(); env = $EnvBlock } $OnlyExisting) {
                    $skDir = Join-Path $HOME ".claude\skills\codex-sky"
                    New-Item -ItemType Directory -Path $skDir -Force | Out-Null
                    Copy-Item -Force $SkillSrc (Join-Path $skDir "SKILL.md")
                    $Configured += "claude-code ($p)"
                }
            }
            "claude-desktop" {
                $p = Join-Path $env:APPDATA "Claude\claude_desktop_config.json"
                if (Set-JsonMcpEntry $p "mcpServers" @{ command = $CuaCmd; args = @(); env = $EnvBlock } $OnlyExisting) {
                    $Configured += "claude-desktop ($p)"
                }
            }
            "cursor" {
                $p = Join-Path $HOME ".cursor\mcp.json"
                if (Set-JsonMcpEntry $p "mcpServers" @{ command = $CuaCmd; args = @(); env = $EnvBlock } $OnlyExisting) {
                    $Configured += "cursor ($p)"
                }
            }
            "windsurf" {
                $p = Join-Path $HOME ".codeium\windsurf\mcp_config.json"
                if (Set-JsonMcpEntry $p "mcpServers" @{ command = $CuaCmd; args = @(); env = $EnvBlock } $OnlyExisting) {
                    $Configured += "windsurf ($p)"
                }
            }
            "opencode" {
                $p = Join-Path $HOME ".config\opencode\opencode.json"
                if (Set-JsonMcpEntry $p "mcp" @{ type = "local"; command = @($CuaCmd); enabled = $true; environment = $EnvBlock } $OnlyExisting) {
                    $Configured += "opencode ($p)"
                }
            }
            "gemini" {
                $p = Join-Path $HOME ".gemini\settings.json"
                if (Set-JsonMcpEntry $p "mcpServers" @{ command = $CuaCmd; args = @(); env = $EnvBlock } $OnlyExisting) {
                    $Configured += "gemini ($p)"
                }
            }
            "zed" {
                $p = Join-Path $env:APPDATA "Zed\settings.json"
                if (Set-JsonMcpEntry $p "context_servers" @{ command = @{ path = $CuaCmd; args = @(); env = $EnvBlock } } $OnlyExisting) {
                    $Configured += "zed ($p)"
                }
            }
            "vscode" {
                $p = Join-Path $env:APPDATA "Code\User\mcp.json"
                if (Set-JsonMcpEntry $p "servers" @{ type = "stdio"; command = $CuaCmd; args = @(); env = $EnvBlock } $OnlyExisting) {
                    $Configured += "vscode ($p)"
                }
            }
        }
    }

    Write-Host "[sky-computer-use-rs] installed binaries into $BinDir"
    Write-Host "[sky-computer-use-rs] configured harnesses:"
    if ($Configured.Count -gt 0) {
        foreach ($c in $Configured) { Write-Host "  - $c" }
    } else {
        Write-Host "  (none auto-detected; pass e.g. -Antigravity, -ClaudeCode, -Cursor)"
    }
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $TempDir
}
