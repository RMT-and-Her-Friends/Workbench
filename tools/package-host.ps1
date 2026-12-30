$ErrorActionPreference = 'Stop'
$bytes = [Convert]::FromBase64String([Console]::In.ReadToEnd())
$plan = [Text.Encoding]::UTF8.GetString($bytes) | ConvertFrom-Json
$pending = $plan.zip + '.' + [Guid]::NewGuid().ToString('N') + '.partial'
$archive = [IO.Compression.ZipFile]::Open($pending, [IO.Compression.ZipArchiveMode]::Create, [Text.Encoding]::UTF8)
try {
    try {
        $buffer = [byte[]]::new(131072)
        foreach ($item in $plan.files) {
            $entry = $archive.CreateEntry($item.name, [IO.Compression.CompressionLevel]::Optimal)
            $hash = [Security.Cryptography.IncrementalHash]::CreateHash([Security.Cryptography.HashAlgorithmName]::SHA256)
            $source = $null
            $target = $null
            try {
                $source = [IO.File]::OpenRead($item.file)
                $target = $entry.Open()
                while (($count = $source.Read($buffer, 0, $buffer.Length)) -gt 0) {
                    $hash.AppendData($buffer, 0, $count)
                    $target.Write($buffer, 0, $count)
                }
                if ([Convert]::ToHexString($hash.GetHashAndReset()) -ne $item.sha256) {
                    throw "Packaging input changed after validation: $($item.name)"
                }
            } finally {
                if ($null -ne $source) { $source.Dispose() }
                $hash.Dispose()
                if ($null -ne $target) { $target.Dispose() }
            }
        }
    } finally { $archive.Dispose() }
    # Publish only a closed, complete archive. Never replace a prior result.
    [IO.File]::Move($pending, $plan.zip)
} catch {
    [IO.File]::Delete($pending)
    throw
}
