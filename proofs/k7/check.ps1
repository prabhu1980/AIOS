# Run in PowerShell 7. Bootstrap is optional and local to the engineering folder.
param([switch]$Bootstrap, [switch]$Mutants, [string]$ToolDir = (Join-Path ([IO.Path]::GetTempPath()) 'aios-lean-4.22.0'))
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$tools = [IO.Path]::GetFullPath($ToolDir)
$version = 'lean-4.22.0-windows'
$archive = Join-Path $tools "$version.tar.zst"
$lean = Join-Path $tools "$version/bin/lean.exe"
$proof = Join-Path $PSScriptRoot 'K7.lean'
if ($Bootstrap) {
    New-Item -ItemType Directory -Path $tools -Force | Out-Null
    if (-not (Test-Path -LiteralPath $archive)) {
        $url = "https://github.com/leanprover/lean4/releases/download/v4.22.0/$version.tar.zst"
        curl.exe --fail --show-error --location --retry 2 --output $archive $url
        if ($LASTEXITCODE) { throw "Lean download failed ($LASTEXITCODE)" }
    }
    if ((Get-FileHash -Algorithm SHA256 -LiteralPath $archive).Hash -ne 'b57d0a5295a6653818ef6e71f0bf1107c8b6575739b18b68460bf61025d52137') {
        throw 'Lean archive SHA-256 differs from the pinned release'
    }
    # Windows bsdtar with zstd. Extract only the compiler and the Init library.
    tar.exe -xf $archive -C $tools "$version/bin" "$version/lib/lean/Init" "$version/lib/lean/Init.*"
    if ($LASTEXITCODE) { throw "Lean extraction failed ($LASTEXITCODE)" }
}

if (-not (Test-Path -LiteralPath $lean)) { throw 'Missing private Lean toolchain. Run with -Bootstrap.' }
if ((Get-FileHash -Algorithm SHA256 -LiteralPath $lean).Hash -ne '9b5af669d8dc9b5826a1f5427584915eeca659e9bf34c7ee72667b93c0bfdcb0') {
    throw 'Unexpected Lean executable'
}
$identity = & $lean --version
if ($LASTEXITCODE -or $identity -notmatch 'version 4\.22\.0, .*commit ba2cbbf09d4978f416e0ebd1fceeebc2c4138c05') {
    throw 'Unexpected Lean release'
}
Write-Output $identity
Write-Output "K7.lean SHA256 $((Get-FileHash -Algorithm SHA256 -LiteralPath $proof).Hash)"
$flags = @('-j', '1', '-DwarningAsError=true')
$checked = @(& $lean @flags $proof 2>&1)
$code = $LASTEXITCODE
$checked | ForEach-Object { Write-Output "$_" }
if ($code) { throw "Proof check failed ($code)" }
$claims = @('invariant', 'generationSafe', 'noRetiredOwner', 'releaseRetires', 'revokeRetires',
            'oldHandle', 'pinnedUntilSettlement', 'duplicateSettlement', 'confirmedRetirement')
foreach ($claim in $claims) {
    $pattern = "^'K7\.$claim' depends on axioms: \[(propext|Classical\.choice|Quot\.sound)(, (propext|Classical\.choice|Quot\.sound))*\]$"
    if (@($checked -cmatch $pattern).Count -ne 1) { throw "Missing or unexpected dependencies for $claim" }
}
Write-Output 'PASS K7 v1 abstract revocation and frame conservation'

if ($Mutants) {
    # Change one rule at a time in memory. Demand a false executable witness,
    # so an unrelated syntax error or missing compiler cannot satisfy this gate.
    $source = Get-Content -LiteralPath $proof -Encoding utf8 -Raw
    $OutputEncoding = [Text.UTF8Encoding]::new($false)
    $faults = @(
        @{Name='reuse a revoked actor epoch'; Match='c.epoch + 1, false'; Replacement='c.epoch, false'},
        @{Name='release an unsettled pin on revoke'; Match='then { p with owner := none } else p'; Replacement='then { p with owner := none, active := none } else p'}
    )
    foreach ($fault in $faults) {
        $mutated = $source.Replace($fault.Match, $fault.Replacement)
        if ($mutated -ceq $source) { throw "Mutation rule absent: $($fault.Name)" }
        $diagnostics = @($mutated | & $lean @flags --stdin 2>&1)
        if ($LASTEXITCODE -eq 0 -or -not ($diagnostics -match "error: tactic 'decide' proved that the proposition")) {
            throw "Mutation did not falsify the trace: $($fault.Name)"
        }
        Write-Output "REJECTED $($fault.Name)"
    }
}
