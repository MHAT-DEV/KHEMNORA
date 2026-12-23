# Shared Authenticode helpers. Dot-source this file; it defines no state.

function Find-SignTool {
    $command = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    $roots = @(
        (Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10'),
        (Join-Path $env:ProgramFiles 'Windows Kits\10')
    )
    foreach ($root in $roots) {
        $kits = Join-Path $root 'bin'
        if (Test-Path -LiteralPath $kits) {
            $found = Get-ChildItem -LiteralPath $kits -Directory |
                Sort-Object Name -Descending |
                ForEach-Object {
                    $directory = $_
                    @('x64', 'x86', 'arm64') | ForEach-Object {
                        Join-Path (Join-Path $directory.FullName $_) 'signtool.exe'
                    }
                } |
                Where-Object { Test-Path -LiteralPath $_ } |
                Select-Object -First 1
            if ($found) { return $found }
        }
        # Some SDK installations ship only the App Certification Kit.
        $certificationKit = Join-Path $root 'App Certification Kit\signtool.exe'
        if (Test-Path -LiteralPath $certificationKit) { return $certificationKit }
    }
    return $null
}
