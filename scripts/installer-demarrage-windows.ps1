# Lance LM Remote a chaque ouverture de session Windows
$dir = $PSScriptRoot
$py = (Get-Command pythonw.exe -ErrorAction Stop).Source
$lnk = (New-Object -ComObject WScript.Shell).CreateShortcut("$([Environment]::GetFolderPath('Startup'))\LM Remote.lnk")
$lnk.TargetPath = $py
$lnk.Arguments = "`"$dir\..\agent\server.py`""
$lnk.WorkingDirectory = $dir
$lnk.Save()
Start-Process $py -ArgumentList "`"$dir\..\agent\server.py`"" -WorkingDirectory $dir
Write-Host "Installe. http://localhost:8765"
