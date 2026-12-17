# Rebuild the inline loops for docs/demo/README.md from the full gallery clips.
# Requires FFmpeg with libvpx and libwebp_anim, and the Git LFS media files.
$ErrorActionPreference = 'Stop'
$demo = Join-Path $PSScriptRoot '../docs/demo'
$media = Join-Path $demo 'media'
$previews = Join-Path $demo 'previews'
New-Item -ItemType Directory -Force -Path $previews | Out-Null

# Every layout has a WebM. Prefer the original panel when an MP4 also exists.
foreach ($overlay in Get-ChildItem -LiteralPath $media -Filter '*.webm' -File) {
    $name = $overlay.BaseName
    $clip = Join-Path $media "$name.mp4"
    $decoder = @()
    if (!(Test-Path -LiteralPath $clip)) {
        $clip = $overlay.FullName
        $decoder = @('-c:v', 'libvpx-vp9') # Preserve alpha on the minimal styles.
    }
    $size = if ($name.EndsWith('-v')) { '132:176' } else { '518:176' }
    $out = Join-Path $previews "$name.webp"
    # Start after the fade so the first frame also works with motion disabled.
    & ffmpeg -nostdin -loglevel error -y @decoder -i $clip -ss 0.5 -t 3.5 -an -vf "fps=12,scale=$($size):flags=lanczos" -c:v libwebp_anim -quality 76 -compression_level 4 -loop 0 $out
    if ($LASTEXITCODE -ne 0) { throw "Failed to encode $name from $clip" }
}
