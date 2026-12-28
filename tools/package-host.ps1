$ErrorActionPreference = 'Stop'
$bytes = [Convert]::FromBase64String([Console]::In.ReadToEnd())
$plan = [Text.Encoding]::UTF8.GetString($bytes) | ConvertFrom-Json
$archive = [IO.Compression.ZipFile]::Open($plan.zip, [IO.Compression.ZipArchiveMode]::Create, [Text.Encoding]::UTF8)
try {
    foreach ($item in $plan.files) {
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
            $archive, $item.file, $item.name, [IO.Compression.CompressionLevel]::Optimal)
    }
} finally {
    $archive.Dispose()
}
