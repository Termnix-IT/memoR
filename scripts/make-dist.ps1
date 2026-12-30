# Builds the distribution zip, target\dist\memoR-<version>-windows-x64.zip, holding:
#   memor.exe                 built with the C runtime linked in, so it runs on a Windows
#                             without the Visual C++ Redistributable
#   README.md, LICENSE-MIT, LICENSE-APACHE
#   THIRD-PARTY-LICENSES.txt  the licenses of every crate linked into memor.exe
# The build goes to its own folder (target\dist), so it does not rebuild target\release.
# Run from anywhere: pwsh scripts/make-dist.ps1

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$triple = 'x86_64-pc-windows-msvc'
$dist = Join-Path $root 'target\dist'

Push-Location $root
try {
    $metadata = cargo metadata --format-version 1 --locked --filter-platform $triple | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
    $package = $metadata.packages | Where-Object { $_.id -eq $metadata.resolve.root }
    $name = "memoR-$($package.version)"

    # Only the target gets the flags: with --target, build scripts and proc macros keep the
    # usual runtime. The other variables would take the place of these flags, even when empty,
    # so they are removed during the build, and every variable is put back as it was afterwards.
    # (Setting one to $null through .NET would leave it set to an empty string.)
    # Panic messages name the source file, and dependencies are built from Cargo's home folder,
    # usually under the user's profile, so its path is replaced: memor.exe must not carry the
    # name of whoever built it. The code some dependencies generate while building lies in this
    # repository's target folder, so the repository's path is replaced as well.
    # CARGO_ENCODED_RUSTFLAGS separates the flags with 0x1F, so a path with spaces stays one
    # flag.
    $flagVariables = 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS', 'RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS'
    $savedFlags = @{}
    foreach ($variable in $flagVariables) {
        $savedFlags[$variable] = [Environment]::GetEnvironmentVariable($variable)
        Remove-Item "Env:$variable" -ErrorAction Ignore
    }
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        '-Ctarget-feature=+crt-static'
        "--remap-path-prefix=$cargoHome=cargo"
        "--remap-path-prefix=$root=memoR"
    ) -join [char]0x1F
    try {
        cargo build --release --locked --target $triple --target-dir $dist
        if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
    }
    finally {
        foreach ($variable in $flagVariables) {
            Remove-Item "Env:$variable" -ErrorAction Ignore
            if ($null -ne $savedFlags[$variable]) { Set-Item "Env:$variable" $savedFlags[$variable] }
        }
    }
    $exe = Join-Path $dist "$triple\release\memor.exe"
    # A DLL a program imports is named in its import table as plain ASCII. If the C runtime
    # was not linked in after all (by a flag set in a Cargo config file, say), stop here
    # rather than ship a memor.exe that needs the Visual C++ Redistributable.
    $image = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($exe))
    foreach ($runtime in 'VCRUNTIME140.dll', 'api-ms-win-crt-') {
        if ($image.IndexOf($runtime, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw "memor.exe still imports $runtime, so the C runtime was not linked in"
        }
    }

    # The crates linked into memor.exe: normal dependencies, walked from memoR, leaving out
    # proc macros, which run while building and are not part of the program. Cargo does not
    # say which crates the linker kept, so this list may hold a few the program never calls.
    $packages = @{}
    foreach ($p in $metadata.packages) { $packages[$p.id] = $p }
    $nodes = @{}
    foreach ($n in $metadata.resolve.nodes) { $nodes[$n.id] = $n }
    $isProcMacro = { param($p) [bool]($p.targets | Where-Object { $_.kind -contains 'proc-macro' }) }
    $linked = [System.Collections.Generic.HashSet[string]]::new()
    $stack = [System.Collections.Generic.Stack[string]]::new()
    $stack.Push($metadata.resolve.root)
    while ($stack.Count -gt 0) {
        $id = $stack.Pop()
        if (-not $linked.Add($id)) { continue }
        foreach ($dep in $nodes[$id].deps) {
            $normal = $dep.dep_kinds | Where-Object { $null -eq $_.kind }
            if ($normal -and -not (& $isProcMacro $packages[$dep.pkg])) { $stack.Push($dep.pkg) }
        }
    }
    [void]$linked.Remove($metadata.resolve.root)
    $crates = $linked | ForEach-Object { $packages[$_] } | Sort-Object name, { [version]($_.version -replace '[-+].*$', '') }

    $rule = '=' * 80
    $notices = [System.Text.StringBuilder]::new()
    [void]$notices.AppendLine("memoR $($package.version) includes the following $($crates.Count) crates. Each is listed")
    [void]$notices.AppendLine('with its license and the license files it ships. A text that already appeared')
    [void]$notices.AppendLine('above is not repeated.')
    $seen = @{}
    foreach ($crate in $crates) {
        $dir = Split-Path $crate.manifest_path
        # License files sit at the top of a crate, and under src for code or data it took in
        # from elsewhere (the Unicode tables of regex-syntax). Those under tests and the like
        # are for files that are not built into the program.
        $pattern = '^(licen[cs]e|copying|copyright|notice|unlicense)'
        $files = @(Get-ChildItem -LiteralPath $dir -File | Where-Object { $_.Name -match $pattern })
        $src = Join-Path $dir 'src'
        if (Test-Path -LiteralPath $src) {
            $files += @(Get-ChildItem -LiteralPath $src -File -Recurse | Where-Object { $_.Name -match $pattern })
        }
        if ($crate.license_file) {
            $files += @(Get-Item -LiteralPath (Join-Path $dir $crate.license_file))
        }
        $files = @($files | Sort-Object FullName -Unique | Sort-Object { $_.FullName.Length }, FullName)
        [void]$notices.AppendLine()
        [void]$notices.AppendLine($rule)
        [void]$notices.AppendLine("$($crate.name) $($crate.version)")
        [void]$notices.AppendLine("License: $($crate.license)")
        if ($crate.repository) { [void]$notices.AppendLine("Repository: $($crate.repository)") }
        if (-not $files) {
            # The texts in the zip cover a crate without license files only when MIT or
            # Apache-2.0 alone lets it be used: not under "MIT AND ..." or "... WITH ...".
            # Whole SPDX identifiers count, so MIT-0 is not MIT ("MIT/Apache-2.0" is an old
            # way to write OR).
            $terms = @("$($crate.license)" -split '[\s()/]+' | Where-Object { $_ })
            $mit = $terms -ccontains 'MIT'
            $apache = $terms -ccontains 'Apache-2.0'
            if (-not ($mit -or $apache) -or $terms -contains 'AND' -or $terms -contains 'WITH') {
                throw "$($crate.name) $($crate.version) ships no license file and is under $($crate.license): add its license text by hand"
            }
            $authors = ($crate.authors | ForEach-Object { $_ -replace '\s*<[^>]*>', '' }) -join ', '
            [void]$notices.AppendLine()
            [void]$notices.AppendLine('This crate ships no license file.')
            if ($apache) {
                [void]$notices.AppendLine('The Apache-2.0 text is in LICENSE-APACHE.')
            }
            if ($mit) {
                [void]$notices.AppendLine("Under MIT, the text in LICENSE-MIT applies with these copyright holders: $authors")
            }
            continue
        }
        foreach ($file in $files) {
            $relative = $file.FullName.Substring($dir.Length + 1).Replace('\', '/')
            $text = ([System.IO.File]::ReadAllText($file.FullName) -replace "`r`n", "`n").Trim()
            [void]$notices.AppendLine()
            if ($seen.ContainsKey($text)) {
                [void]$notices.AppendLine("${relative}: the same text as $($seen[$text]).")
            }
            else {
                $seen[$text] = "$relative of $($crate.name) $($crate.version)"
                [void]$notices.AppendLine("--- $relative ---")
                [void]$notices.AppendLine($text)
            }
        }
    }

    $stage = Join-Path $dist $name
    if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
    New-Item -ItemType Directory -Path $stage | Out-Null
    Copy-Item $exe $stage
    foreach ($file in 'README.md', 'LICENSE-MIT', 'LICENSE-APACHE') { Copy-Item (Join-Path $root $file) $stage }
    $utf8 = [System.Text.UTF8Encoding]::new($false)
    [System.IO.File]::WriteAllText((Join-Path $stage 'THIRD-PARTY-LICENSES.txt'), ($notices.ToString() -replace "`r?`n", "`r`n"), $utf8)

    $zip = Join-Path $dist "$name-windows-x64.zip"
    if (Test-Path $zip) { Remove-Item -Force $zip }
    Compress-Archive -Path $stage -DestinationPath $zip
    "Wrote $zip ($([math]::Round((Get-Item $zip).Length / 1MB, 1)) MB, $($crates.Count) crates in THIRD-PARTY-LICENSES.txt)"
}
finally {
    Pop-Location
}
