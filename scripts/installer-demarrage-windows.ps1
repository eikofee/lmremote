# Lance l'agent LM Remote a chaque ouverture de session Windows (lmremote.exe a cote de scripts\)
$exe = (Resolve-Path "$PSScriptRoot\..\lmremote.exe").Path
$data = Join-Path $env:APPDATA "lmremote"
New-Item -ItemType Directory -Force $data | Out-Null
$lnk = (New-Object -ComObject WScript.Shell).CreateShortcut("$([Environment]::GetFolderPath('Startup'))\LM Remote.lnk")
$lnk.TargetPath = $exe
$lnk.Arguments = "agent --dir `"$data`""
$lnk.WindowStyle = 7
$lnk.Save()
Start-Process $exe -ArgumentList "agent --dir `"$data`"" -WindowStyle Hidden
Write-Host "Installe. http://localhost:8765"
