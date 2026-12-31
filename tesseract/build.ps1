# Builds Tesseract into the folder "ocr", with the model of printed Hebrew and
# the licences. Run on Windows, from the folder of the repository.
$ErrorActionPreference = "Stop"
$triplet = "x64-one-file"
$vcpkg = $env:VCPKG_INSTALLATION_ROOT
& "$vcpkg\vcpkg.exe" install "tesseract[core]:$triplet" --overlay-triplets="$PSScriptRoot\triplets" --clean-after-build
if ($LASTEXITCODE) { throw "vcpkg" }
$from = "$vcpkg\installed\$triplet"
New-Item -ItemType Directory -Force ocr\tessdata, ocr\licenses | Out-Null
Copy-Item "$from\tools\tesseract\tesseract.exe" ocr\
Get-ChildItem "$from\share\*\copyright" | ForEach-Object {
  Copy-Item $_ "ocr\licenses\$($_.Directory.Name).txt"
}
$model = "ocr\tessdata\heb.traineddata"
Invoke-WebRequest "https://raw.githubusercontent.com/tesseract-ocr/tessdata_best/main/heb.traineddata" -OutFile $model
$sum = (Get-FileHash $model -Algorithm SHA256).Hash
if ($sum -ne "dbaa827aea6bc21215638447f17783a1004987c2d0bf5573d111fee397abdae5") { throw "the model has changed: $sum" }
